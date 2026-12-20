import {test} from "node:test"
import assert from "node:assert/strict"
import {Reader, invitation, readPacket, redeem, AccessUnits, avcCodec} from "../wire.mjs"

function reader(...chunks) {
  return new Reader(new ReadableStream({
    start(controller) {
      for (const bytes of chunks) controller.enqueue(bytes.slice())
      controller.close()
    }
  }))
}

function packet(body, kind = 3, flags = 8) {
  const bytes = new Uint8Array(body.length + 20)
  const h = new DataView(bytes.buffer)
  h.setUint16(0, 0xae7d, true)
  h.setUint8(2, 1)
  h.setUint8(3, kind)
  h.setUint16(4, flags, true)
  h.setUint32(6, 0xffffffff, true)
  h.setBigUint64(10, 128988113355n, true)
  h.setUint16(18, body.length, true)
  bytes.set(body, 20)
  return bytes
}

test("only a private HTTPS origin and an exact SHA-256 pin can join", () => {
  const pin = "1a".repeat(32)
  const root = "https://192.168.30.2:49449/watch/#"
  const {endpoint, options} = invitation(root + pin)
  assert.equal(endpoint, "https://192.168.30.2:49449/watch/v1")
  assert.equal(options.allowPooling, false)
  assert.deepEqual(options.serverCertificateHashes, [{algorithm:"sha-256",value:new Uint8Array(32).fill(0x1a)}])
  for (const invalid of [
    root, root + pin + "00", root + "g".repeat(64),
    root.replace("https:", "http:") + pin, root.replace("192.168.30.2","8.8.8.8") + pin,
    root.replace("192.168.30.2","user:pw@10.0.0.4") + pin,
    root.replace("192.168.30.2","localhost.example") + pin, root.replace("#","?token=bad#") + pin
  ]) assert.throws(() => invitation(invalid))
})

test("the client writes only a hello and one grant echo, then sends FIN", async () => {
  const token = crypto.getRandomValues(new Uint8Array(128))
  token.set(new TextEncoder().encode("AD/1 viewer only"))
  const writes = []
  const writer = {
    write(bytes) { writes.push(bytes.slice()) },
    close() { writes.push("FIN") }
  }
  const ready = Uint8Array.of(65,68,82,1)
  await redeem(writer, reader(token.slice(0,89), new Uint8Array([...token.slice(89), ...ready])))
  assert.deepEqual(writes, [Uint8Array.of(65,68,87,1), token, "FIN"])
  writes.length = 0
  token[0] = 0
  await assert.rejects(redeem(writer, reader(token, ready)))
  assert.equal(writes.length, 1)
})

test("fragmented headers and coalesced payloads preserve order", async () => {
  const bytes = packet(Uint8Array.of(9,8,7,6))
  for (let split = 1; split < bytes.length; split++) {
    const input = reader(bytes.slice(0,split), Uint8Array.of(...bytes.slice(split), ...bytes))
    const first = await readPacket(input)
    assert.deepEqual(first, await readPacket(input))
    assert.equal(first.pts, 128988113355)
    assert.equal(first.sequence, 0xffffffff)
    assert.deepEqual(first.body, Uint8Array.of(9,8,7,6))
    await assert.rejects(readPacket(input))
  }
})

test("reject unshared, malformed, reserved and input records before decode", async () => {
  const b = Uint8Array.of(1,2)
  for (const wire of [packet(b,3,0), packet(b,3,9), packet(b,1,12), packet(b,16), packet(b,2),
    packet(b,48), packet(new Uint8Array(1181)), packet(b).slice(0,21)]) {
    await assert.rejects(readPacket(reader(wire)))
  }
  const bad = packet(b)
  bad[17] = 255
  await assert.rejects(readPacket(reader(bad)))
})

function slice(seq,pts,index,count,key=true) {
  const last = index + 1 === count
  const body = new Uint8Array((last ? 64 : 1000) + 4)
  const view = new DataView(body.buffer)
  view.setUint16(0,index,true)
  view.setUint16(2,count,true)
  body.fill(index+1, 4)
  return {sequence:seq,pts,flags:8 + Number(key) + 2*Number(last),body}
}

test("discard damaged access units and deltas until a complete IDR", () => {
  const units = new AccessUnits()
  assert.equal(units.push(slice(0xffffffff,1,0,2)),null)
  const first = units.push(slice(0,1,1,2))
  assert.equal(first.data.length,1064)
  assert.equal(first.data[1000],2)
  assert.equal(units.push(slice(1,2,0,3,false)),null)
  assert.equal(units.push(slice(3,2,2,3,false)),null)
  assert.equal(units.push(slice(4,3,0,1,false)),null)
  assert.equal(units.push(slice(5,4,0,1)).type,"key")
  assert.equal(units.push(slice(6,5,0,1,false)).type,"delta")
  for (const invalid of [slice(7,6,1,1), slice(7,6,0,526), slice(7,6,0,0)]) assert.throws(() => units.push(invalid))
  units.reset()
  assert.ok(units.storage.every(b => b===0))
})

test("AVC configuration comes from SPS, requires PPS and IDR", () => {
  const key = Uint8Array.of(0,0,0,1,0x67,0x64,0,0x29,0,0,1,0x68,2,0,0,0,1,0x65,9)
  assert.equal(avcCodec(key),"avc1.640029")
  assert.throws(() => avcCodec(key.subarray(0,13)))
  assert.throws(() => avcCodec(key.subarray(8)))
})

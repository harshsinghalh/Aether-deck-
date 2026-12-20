// Fixed-size readers retain only the current transport chunk and one packet.
export class Reader {
  constructor(stream) {
    this.reader = stream.getReader()
    this.pending = new Uint8Array()
  }
  async exact(size) {
    if (!Number.isInteger(size) || size < 1 || size > 1180) throw Error("Invalid read length")
    const out = new Uint8Array(size)
    for (let used = 0; used < size;) {
      if (!this.pending.length) {
        const {value, done} = await this.reader.read()
        if (done) throw Error("Stream ended")
        this.pending = value
        if (!value.length) continue
      }
      const take = Math.min(size - used, this.pending.length)
      out.set(this.pending.subarray(0, take), used)
      this.pending.fill(0, 0, take)
      this.pending = this.pending.subarray(take)
      used += take
    }
    return out
  }
  cancel() {
    this.pending.fill(0)
    return this.reader.cancel().catch(() => {})
  }
}

export function invitation(href) {
  const url = new URL(href)
  const parts = url.hostname.split(".").map(Number)
  const [a, b] = parts
  const local = parts.length === 4 && parts.every(x => Number.isInteger(x) && x >= 0 && x <= 255) &&
    (a === 10 || a === 127 || a === 192 && b === 168 || a === 172 && b >= 16 && b <= 31 || a === 169 && b === 254)
  if (url.protocol !== "https:" || !local || url.username || url.password || url.search ||
      url.pathname !== "/watch/" || url.port === "0" || !/^#[0-9a-f]{64}$/i.test(url.hash)) {
    throw Error("Invalid local invitation")
  }
  const value = Uint8Array.from(url.hash.slice(1).match(/../g), s => parseInt(s, 16))
  return {endpoint: url.origin + "/watch/v1", options: {
    allowPooling: false, serverCertificateHashes: [{algorithm: "sha-256", value}]
  }}
}

// Only two writes are possible. The host verifies and consumes the Ed25519
// grant against this connection's exporter. The client never sends game input.
export async function redeem(writer, reader) {
  await writer.write(Uint8Array.of(65, 68, 87, 1))
  const token = await reader.exact(128)
  try {
    if (new TextDecoder().decode(token.subarray(0, 16)) !== "AD/1 viewer only") throw Error("Invalid grant")
    await writer.write(token)
    await writer.close()
  } finally { token.fill(0) }
  const response = await reader.exact(4)
  if (!response.every((b, i) => b === [65,68,82,1][i])) throw Error("Access refused")
}

export async function readPacket(reader) {
  const h = new DataView((await reader.exact(20)).buffer)
  const kind = h.getUint8(3)
  const flags = h.getUint16(4, true)
  const size = h.getUint16(18, true)
  const pts = Number(h.getBigUint64(10, true))
  if (h.getUint16(0, true) !== 0xae7d || h.getUint8(2) !== 1 ||
      !Number.isSafeInteger(pts) || !size || size > 1180 || !(flags & 8) ||
      !((kind === 1 && !(flags & ~11)) || (kind === 3 && flags === 8))) throw Error("Invalid viewing packet")
  return {kind, flags, sequence: h.getUint32(6, true), pts, body: await reader.exact(size)}
}

export class AccessUnits {
  constructor() {
    this.storage = new Uint8Array(512 * 1024)
    this.expected = null
    this.last = -1
    this.reset()
  }
  reset() {
    this.storage.fill(0)
    this.index = 0
    this.needsKey = true
  }
  // Reliable ordered stream. A gap means the host dropped a queued packet.
  // Drain through the next full key frame before feeding the decoder again.
  push({sequence, pts, flags, body}) {
    if (body.length < 5) throw Error("Missing slice")
    const i = body[0] + 256 * body[1], n = body[2] + 256 * body[3]
    const key = Boolean(flags & 1), last = Boolean(flags & 2)
    const len = body.length - 4
    if (n > 525 || i >= n || (i + 1 === n) !== last || len > 1000 ||
        (!last && len !== 1000) || i * 1000 + len > this.storage.length) throw Error("Invalid slice bounds")
    if (this.expected !== null && sequence !== this.expected) this.reset()
    this.expected = (sequence + 1) >>> 0
    if (!i) {
      if (this.index) this.reset()
      this.pts = pts
      this.count = n
      this.key = key
    }
    if (i !== this.index || this.pts !== pts || this.count !== n || this.key !== key || pts <= this.last) {
      this.reset()
      return null
    }
    if (this.needsKey && !key) return null
    this.storage.set(body.subarray(4), i * 1000)
    this.index++
    if (!last) return null
    this.index = 0
    this.last = pts
    this.needsKey = false
    return {type: key ? "key" : "delta", timestamp: pts, data: this.storage.subarray(0, i * 1000 + len)}
  }
}

// WebCodecs AVC accepts Annex B when the decoder has no avcC description.
// Derive the codec profile and level from the key frame's parameter sets.
export function avcCodec(unit) {
  let codec, pps = false, idr = false
  for (let i = 0; i + 3 < unit.length; i++) {
    if (unit[i] || unit[i+1] || unit[i+2] !== 1) continue
    const type = unit[i+3] & 31
    if (type === 7 && i + 6 < unit.length) {
      codec = "avc1." + Array.from(unit.subarray(i+4, i+7), b => b.toString(16).padStart(2, "0")).join("")
    }
    if (type === 8) pps = true
    if (type === 5) idr = true
    i += 3
  }
  if (!codec || !pps || !idr) throw Error("Key frame missing SPS, PPS or IDR")
  return codec
}

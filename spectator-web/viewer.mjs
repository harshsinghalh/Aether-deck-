import {Reader, invitation, redeem, readPacket, AccessUnits, avcCodec} from "./wire.mjs"

const $ = id => document.getElementById(id)
const canvas = document.querySelector("canvas")
const context = canvas.getContext("2d", {alpha: false})
const welcome = (title, detail) => {
  $("sheet").hidden = false
  $("headline").textContent = title
  $("detail").textContent = detail
  $("event").textContent = title
}
let target, active

class Playback {
  constructor() {
    this.units = new AccessUnits()
    this.audioPTS = -1
    this.timeout = setTimeout(() => this.stop("Invitation expired", "Request a fresh invitation from the host."), 65000)
  }
  async start() {
    document.body.classList.add("active")
    $("join").hidden = true
    $("leave").hidden = false
    welcome("Connecting", "Checking the host certificate on your local network.")
    const fail = () => this.stop("Playback stopped", "The browser could not decode the shared stream.")
    this.audio = new AudioContext({sampleRate: 48000, latencyHint:"interactive"})
    this.gain = this.audio.createGain()
    this.gain.connect(this.audio.destination)
    await this.audio.resume()
    if (this.done) return
    this.sound = new AudioDecoder({output: data => this.play(data), error: fail})
    this.sound.configure({codec:"opus", sampleRate:48000, numberOfChannels:2})
    this.video = new VideoDecoder({output: frame => this.paint(frame), error: fail})
    this.link = new WebTransport(target.endpoint, target.options)
    const closed = () => this.stop("Session ended", "The connection closed. Ask the host for a new invitation.")
    this.link.closed.then(closed, closed)
    await this.link.ready
    if (this.done) return
    welcome("Waiting for approval", "The host must approve this screen before you can watch.")
    const stream = await this.link.createBidirectionalStream()
    this.reader = new Reader(stream.readable)
    await redeem(stream.writable.getWriter(), this.reader)
    if (this.done) return
    clearTimeout(this.timeout)
    welcome("Access approved", "Waiting for the next complete video frame.")
    this.watchdog = setInterval(() => {
      if (performance.now() - this.lastFrame > 10000) this.stop("Stream paused", "The host stopped sending playable video. Request a new invitation.")
    }, 1000)
    this.lastFrame = performance.now()
    while (!this.done) {
      const packet = await readPacket(this.reader)
      try {
        if (this.done) return
        if (packet.kind === 3) this.decodeAudio(packet)
        else this.decodeVideo(packet)
      } finally { packet.body.fill(0) }
    }
  }

  decodeVideo(packet) {
    const frame = this.units.push(packet)
    if (!frame) return
    if (this.video.decodeQueueSize > 6) {
      this.units.reset()
      this.video.reset()
      this.codec = null
      return
    }
    if (frame.type === "key") {
      const codec = avcCodec(frame.data)
      if (this.codec !== codec) {
        this.video.configure({codec, optimizeForLatency:true})
        this.codec = codec
      }
    }
    this.video.decode(new EncodedVideoChunk(frame))
    frame.data.fill(0)
  }

  decodeAudio({pts,body}) {
    if (pts <= this.audioPTS || this.sound.decodeQueueSize > 24) return
    this.audioPTS = pts
    this.sound.decode(new EncodedAudioChunk({timestamp:pts,type:"key",data:body}))
  }

  play(data) {
    try {
      if (this.done || !this.firstPicture || this.audio.state !== "running") return
      const now = this.audio.currentTime
      if (this.next > now + .12) return
      const buffer = this.audio.createBuffer(data.numberOfChannels, data.numberOfFrames, data.sampleRate)
      for (let i = 0; i < data.numberOfChannels; i++) {
        data.copyTo(buffer.getChannelData(i), {planeIndex:i,format:"f32-planar"})
      }
      const source = this.audio.createBufferSource()
      source.buffer = buffer
      source.connect(this.gain)
      const at = this.next > now ? this.next : now + .012
      source.start(at)
      this.next = at + buffer.duration
      $("sound").hidden = false
    } finally { data.close() }
  }

  paint(frame) {
    try {
      if (this.done) return
      if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
        canvas.width = frame.displayWidth
        canvas.height = frame.displayHeight
      }
      context.drawImage(frame,0,0,canvas.width,canvas.height)
      this.lastFrame = performance.now()
      if (!this.firstPicture) {
        this.firstPicture = true
        document.body.classList.add("live")
        $("mode").textContent = "Live"
        $("event").textContent = "Watching live"
        $("full").hidden = !document.fullscreenEnabled
        $("sheet").hidden = true
        canvas.hidden = false
      }
    } finally { frame.close() }
  }

  stop(title = "You left the session", detail = "Open a new invitation to watch again.") {
    if (this.done) return
    this.done = true
    clearTimeout(this.timeout)
    clearInterval(this.watchdog)
    this.units.reset()
    this.reader?.cancel()
    this.link?.close()
    for (const decoder of [this.video,this.sound]) {
      if (decoder && decoder.state !== "closed") decoder.close()
    }
    this.audio?.close().catch(() => {})
    canvas.width = 1
    canvas.hidden = true
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {})
    document.body.className = ""
    $("mode").textContent = "Spectator"
    for (const id of ["full","sound","leave"]) $(id).hidden = true
    welcome(title, detail)
  }
}

$("join").onclick = () => {
  if (!target || active) return
  active = new Playback()
  active.start().catch(() => active.stop("Unable to watch", "Check the invitation, host approval and local network."))
}
$("sound").onclick = () => {
  const muted = active.gain.gain.value !== 0
  active.gain.gain.value = muted ? 0 : 1
  $("sound").textContent = muted ? "Unmute" : "Mute"
  $("sound").setAttribute("aria-pressed", String(muted))
}
$("leave").onclick = () => active.stop()
$("full").onclick = () => {
  const action = document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()
  action.catch(() => { $("event").textContent = "Full screen unavailable" })
}
document.onfullscreenchange = () => { $("full").textContent = document.fullscreenElement ? "Exit full screen" : "Full screen" }
window.addEventListener("pagehide", () => active?.stop())
if (!isSecureContext || location.protocol !== "https:") {
  welcome("Trusted connection required", "Open the invitation over trusted HTTPS. Keep certificate checks enabled.")
} else if (![window.WebTransport, window.VideoDecoder, window.AudioDecoder, window.AudioContext].every(Boolean)) {
  welcome("Playback unavailable", "Use a browser with WebTransport and WebCodecs for video and audio.")
} else {
  try {
    target = invitation(location.href)
    history.replaceState(null, "", location.pathname)
    $("join").hidden = false
    welcome("Watch together", "Ask the host to share their game on this screen. Only the player can control it.")
  } catch {
    target = null
    welcome("Invitation required", "Scan the host’s spectator QR code to watch on this screen.")
  }
}

'use strict'
// Images. Drag to select an area.

V.views.image = {
  ownSelection: true,
  reveal: V.reveal,

  open(model) {
    const { el } = V
    this.area = null
    this.frame = el('div', { class: 'picture' },
      this.image = el('img', { src: V.media(model.src), alt: model.name ?? '', draggable: 'false', onload: () => { this.resize(); V.mark(); V.report(true) },
        onerror: () => this.frame.replaceChildren(el('p', { class: 'empty' }, 'This image can’t be shown.')) }),
      this.box = el('div', { class: 'area', hidden: true }))
    V.stage.append(this.frame)
    this.frame.addEventListener('pointerdown', event => this.press(event))
  },

  resize() {
    const { naturalWidth: w, naturalHeight: h } = this.image ?? {}
    if (!w) return
    const room = [V.stage.clientWidth - 32, V.stage.clientHeight - 32]
    const scale = V.scale ?? Math.min(1, room[0] / w, room[1] / h)
    this.frame.style.width = `${Math.max(1, w * scale)}px`
    this.draw()
  },

  point(event) {
    const box = this.frame.getBoundingClientRect()
    return [V.clamp((event.clientX - box.left) / box.width, 0, 1), V.clamp((event.clientY - box.top) / box.height, 0, 1)]
  },

  press(event) {
    if (event.button || event.target.closest('button')) return
    event.preventDefault()
    V.stage.focus({ preventScroll: true })
    const [x, y] = this.point(event)
    this.area = null
    this.draw()
    V.select(null)
    const move = next => {
      const [a, b] = this.point(next)
      this.area = { x: Math.min(x, a), y: Math.min(y, b), w: Math.abs(a - x), h: Math.abs(b - y) }
      this.draw()
    }
    this.frame.setPointerCapture(event.pointerId)
    this.frame.addEventListener('pointermove', move)
    this.frame.addEventListener('pointerup', () => {
      this.frame.removeEventListener('pointermove', move)
      if (this.area && (this.area.w < 0.005 || this.area.h < 0.005)) this.area = null
      this.draw()
      this.cleared()
    }, { once: true })
  },

  draw() {
    this.box.hidden = !this.area
    if (!this.area) return
    for (const [key, side] of [['x', 'left'], ['y', 'top'], ['w', 'width'], ['h', 'height']]) this.box.style[side] = `${this.area[key] * 100}%`
  },

  at: area => 'rect=' + [area.x, area.y, area.w, area.h].map(value => Number(value.toFixed(4))).join(','),

  cleared() {
    if (!this.area) return V.select(null)
    V.select({ at: this.at(this.area), text: '', rect: V.rect(this.box.getBoundingClientRect()) })
  },

  blocks: () => [],

  locate(place) {
    if (!place.rect || !this.frame.isConnected) return []
    // An area has no element of its own.
    const box = () => {
      const frame = this.frame.getBoundingClientRect(), { x, y, w, h } = place.rect
      return new DOMRect(frame.left + x * frame.width, frame.top + y * frame.height, w * frame.width, h * frame.height)
    }
    return [{ getBoundingClientRect: box }]
  },

  show(place) {
    if (!place.rect) return false
    this.area = place.rect
    this.draw()
    this.box.classList.add('here')
    setTimeout(() => this.box.classList.remove('here'), 6000)
    V.reveal([this.box])
    return true
  },

  position() {
    const { naturalWidth: w, naturalHeight: h } = this.image
    return { at: this.area ? this.at(this.area) : '', label: w ? `${w.toLocaleString()} × ${h.toLocaleString()}` : '' }
  }
}

export function bindDialogViewport(positioner: HTMLDivElement | null) {
  const viewport = window.visualViewport
  if (!positioner || !viewport) return

  const sync = () => {
    positioner.style.setProperty('--dialog-top', `${viewport.offsetTop}px`)
    positioner.style.setProperty('--dialog-height', `${viewport.height}px`)
  }

  sync()
  viewport.addEventListener('resize', sync)
  viewport.addEventListener('scroll', sync)
  return () => {
    viewport.removeEventListener('resize', sync)
    viewport.removeEventListener('scroll', sync)
  }
}

type Swipe = {
  startX: number
  startY: number
  lastY: number
  offset: number
  target: Element
}

export function bindFlyoutSwipe(panel: HTMLDivElement, dismiss: () => void) {
  let swipe: Swipe | null = null

  function reset() {
    swipe = null
    panel.removeAttribute('data-dragging')
    panel.style.removeProperty('--dialog-drag')
  }

  function start(event: TouchEvent) {
    reset()
    const touch = event.touches[0]
    const target = event.target
    if (event.touches.length !== 1 || !touch || !(target instanceof Element)
      || target.closest('input, textarea, select, [contenteditable]')
      || getComputedStyle(panel).getPropertyValue('--dialog-swipe').trim() !== 'enabled') return
    swipe = {startX: touch.clientX, startY: touch.clientY, lastY: touch.clientY, offset: 0, target}
  }

  function move(event: TouchEvent) {
    const touch = event.touches[0]
    if (!swipe || !touch || !event.cancelable) return
    if (event.touches.length !== 1) return reset()
    const offsetY = touch.clientY - swipe.startY
    if (!panel.hasAttribute('data-dragging')) {
      if (Math.abs(offsetY) < 6 && Math.abs(touch.clientX - swipe.startX) < 6) return
      if (offsetY <= Math.abs(touch.clientX - swipe.startX)) return reset()
      panel.setAttribute('data-dragging', '')
    }
    event.preventDefault()

    let remaining = touch.clientY - swipe.lastY
    swipe.lastY = touch.clientY
    if (remaining > 0) {
      for (let element: Element | null = swipe.target; element && remaining > 0; element = element.parentElement) {
        if (element.scrollTop > 0 && /^(auto|scroll)$/.test(getComputedStyle(element).overflowY)) {
          const before = element.scrollTop
          element.scrollTop = Math.max(0, before - remaining)
          remaining = Math.max(0, remaining - (before - element.scrollTop))
        }
        if (element === panel) break
      }
    }
    swipe.offset = Math.max(0, swipe.offset + remaining)
    panel.style.setProperty('--dialog-drag', `${swipe.offset}px`)
  }

  function finish() {
    const shouldDismiss = (swipe?.offset ?? 0) > 64
    reset()
    if (shouldDismiss) dismiss()
  }

  panel.addEventListener('touchstart', start, {passive: true})
  panel.addEventListener('touchmove', move, {passive: false})
  panel.addEventListener('touchend', finish)
  panel.addEventListener('touchcancel', reset)
  return () => {
    reset()
    panel.removeEventListener('touchstart', start)
    panel.removeEventListener('touchmove', move)
    panel.removeEventListener('touchend', finish)
    panel.removeEventListener('touchcancel', reset)
  }
}

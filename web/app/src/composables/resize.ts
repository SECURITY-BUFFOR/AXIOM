import { onBeforeUnmount, ref } from 'vue';

/**
 * Drag a vertical divider to resize a panel. `invert` for panels on the right (dragging left
 * makes them wider). Also resizable with the arrow keys when the handle has focus.
 */
export function usePanelResize(get: () => number, set: (w: number) => void, opts: { min: number; max: number; invert?: boolean }) {
  const resizing = ref(false);
  let startX = 0;
  let startW = 0;
  const clamp = (w: number) => Math.round(Math.min(opts.max, Math.max(opts.min, w)));

  function move(e: PointerEvent) {
    const dx = e.clientX - startX;
    set(clamp(startW + (opts.invert ? -dx : dx)));
  }
  function stop() {
    resizing.value = false;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', stop);
  }
  function startResize(e: PointerEvent) {
    e.preventDefault();
    startX = e.clientX;
    startW = get();
    resizing.value = true;
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', stop);
  }
  function onKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 48 : 16;
    if (e.key === 'ArrowLeft') set(clamp(get() + (opts.invert ? step : -step)));
    else if (e.key === 'ArrowRight') set(clamp(get() + (opts.invert ? -step : step)));
    else return;
    e.preventDefault();
  }
  onBeforeUnmount(stop);
  return { resizing, startResize, onKey };
}

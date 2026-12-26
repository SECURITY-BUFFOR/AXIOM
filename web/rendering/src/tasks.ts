// Asynchronous work started by components (charts, diagrams, QR codes). The render is complete
// only when nothing is pending any more.
import { nextTick } from 'vue';

const pending = new Map<number, { label: string; promise: Promise<unknown> }>();
let nextId = 1;

/** Registers a piece of asynchronous work; the returned promise is the given one. */
export function track<T>(label: string, promise: Promise<T>): Promise<T> {
  const id = nextId++;
  const settled = promise.then(
    () => undefined,
    () => undefined,
  );
  pending.set(id, { label, promise: settled });
  void settled.then(() => pending.delete(id));
  return promise;
}

function sleep(ms: number): Promise<'timeout'> {
  return new Promise((resolve) => setTimeout(() => resolve('timeout'), Math.max(0, ms)));
}

/**
 * Waits until no tracked work is pending (work started while waiting counts too), or until the
 * deadline (epoch ms). Returns the labels of the work still pending at the deadline.
 */
export async function settle(deadline: number): Promise<string[]> {
  for (;;) {
    await nextTick();
    if (!pending.size) {
      // Components may start work in their mount hooks after the tick; look once more.
      await new Promise((resolve) => setTimeout(resolve, 0));
      await nextTick();
      if (!pending.size) return [];
    }
    const current = [...pending.values()].map((p) => p.promise);
    const outcome = await Promise.race([Promise.all(current), sleep(deadline - Date.now())]);
    if (outcome === 'timeout' && pending.size) return [...pending.values()].map((p) => p.label);
  }
}

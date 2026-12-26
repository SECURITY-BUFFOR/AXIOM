// Entry point of the render bundle (see PROTOCOL.md). Exposes `window.AxiomRender`.
import { render, type RenderJob, type RenderResult } from './pipeline';

declare const __AXIOM_RENDER_PROTOCOL__: number;

type RenderState = 'ready' | 'running' | 'done';

interface AxiomRenderApi {
  /** Protocol version (incremented on incompatible changes). */
  readonly protocol: number;
  /** `ready` before a job, `running`, then `done` (result available). */
  readonly state: RenderState;
  /** The result once `state` is `done`, else null. */
  readonly result: RenderResult | null;
  /** Renders one job; resolves with the result (never rejects for template problems). */
  render(job: RenderJob): Promise<RenderResult>;
}

let state: RenderState = 'ready';
let result: RenderResult | null = null;

async function run(job: RenderJob): Promise<RenderResult> {
  if (state !== 'ready') throw new Error('A render job was already started in this page');
  state = 'running';
  try {
    result = await render(job ?? ({} as RenderJob));
  } catch (err) {
    // Unexpected failure of the runtime itself: still deliver a result.
    result = {
      status: 'failed',
      html: '',
      messages: [
        {
          level: 'error',
          message: 'Report rendering failed',
          details: err instanceof Error ? `${err.message}\n${err.stack ?? ''}` : String(err),
          location: null,
        },
      ],
      meta: {},
      timings: {},
    };
  }
  state = 'done';
  window.dispatchEvent(new CustomEvent('axiom-render-done'));
  return result;
}

const api: AxiomRenderApi = {
  protocol: __AXIOM_RENDER_PROTOCOL__,
  get state() {
    return state;
  },
  get result() {
    return result;
  },
  render: run,
};

Object.defineProperty(window, 'AxiomRender', { value: Object.freeze(api), writable: false, configurable: false });

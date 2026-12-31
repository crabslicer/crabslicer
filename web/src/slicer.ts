// SPDX-License-Identifier: AGPL-3.0-only

import type { Request, Response, Sliced } from './messages';

export interface SlicerEvents {
  onBusy(): void;
  onSliced(result: Sliced): void;
  onFailed(message: string): void;
}

/** The slicing worker. Only the answer to the latest request is passed on. */
export class Slicer {
  private worker: Worker | undefined;
  private latest = 0;
  private hasModel = false;

  constructor(private events: SlicerEvents) {
    this.worker = this.startWorker();
  }

  open(name: string, bytes: ArrayBuffer, layerHeight: number): void {
    this.hasModel = true;
    this.send({ type: 'open', id: ++this.latest, name, bytes, layerHeight }, [bytes]);
  }

  slice(layerHeight: number): void {
    if (this.hasModel) {
      this.send({ type: 'slice', id: ++this.latest, layerHeight });
    }
  }

  private send(request: Request, transfer: Transferable[] = []): void {
    this.events.onBusy();
    this.worker ??= this.startWorker();
    this.worker.postMessage(request, transfer);
  }

  private startWorker(): Worker {
    const worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' });

    worker.addEventListener('message', (event: MessageEvent<Response>) => {
      const response = event.data;

      if (response.type === 'crashed') {
        this.crashed(response.reason);
      } else if (response.id !== this.latest) {
        return;
      } else if (response.type === 'sliced') {
        this.events.onSliced(response.result);
      } else {
        this.events.onFailed(response.message);
      }
    });

    worker.addEventListener('error', (event) => this.crashed(event.message));

    return worker;
  }

  private crashed(reason: string | undefined): void {
    console.error('The slicing engine stopped:', reason || 'it could not be loaded');

    // The next model starts a new one. Starting it here would go on forever if the engine cannot be loaded.
    this.worker?.terminate();
    this.worker = undefined;
    this.hasModel = false;
    this.events.onFailed('the engine did not start, or ran out of memory. Open the model again');
  }
}

// SPDX-License-Identifier: AGPL-3.0-only

import type { Choice, Choices, Request, Response, Sliced } from './messages';

export interface SlicerEvents {
  onBusy(): void;
  /** What there is to choose from. The model is still to be sliced. */
  onChosen(choices: Choices): void;
  onSliced(result: Sliced): void;
  onFailed(message: string): void;
  onGcode(name: string, text: string): void;
  onGcodeFailed(message: string): void;
}

/** The slicing worker. Only the answer to the latest request is passed on. */
export class Slicer {
  private worker: Worker | undefined;
  private latest = 0;
  private hasModel = false;

  constructor(private events: SlicerEvents) {
    this.worker = this.startWorker();
  }

  open(name: string, bytes: ArrayBuffer, choice: Choice): void {
    this.hasModel = true;
    this.events.onBusy();
    this.send({ type: 'open', id: ++this.latest, name, bytes, choice }, [bytes]);
  }

  slice(choice: Choice): void {
    if (this.hasModel) {
      this.events.onBusy();
      this.send({ type: 'slice', id: ++this.latest, choice });
    }
  }

  makeGcode(choice: Choice): void {
    if (this.hasModel) {
      this.send({ type: 'gcode', id: ++this.latest, choice });
    }
  }

  private send(request: Request, transfer: Transferable[] = []): void {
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
      } else if (response.type === 'chosen') {
        this.events.onChosen(response.choices);
      } else if (response.type === 'sliced') {
        this.events.onSliced(response.result);
      } else if (response.type === 'gcode') {
        this.events.onGcode(response.name, response.text);
      } else if (response.type === 'gcodeFailed') {
        this.events.onGcodeFailed(response.message);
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

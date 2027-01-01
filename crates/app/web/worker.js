// SPDX-License-Identifier: AGPL-3.0-only

// Slices once, away from the page. See crates/app/src/task.rs.

import { initSync, slice_in_worker } from './crabslicer_app.js';

addEventListener('message', ({ data: [module, ...order] }) => {
  initSync({ module });

  const answer = slice_in_worker(...order);
  const buffers = Array.isArray(answer) ? answer.filter(ArrayBuffer.isView).map(({ buffer }) => buffer) : [];
  postMessage(answer, { transfer: buffers });
});

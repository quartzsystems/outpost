// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// jsdom lacks a few browser APIs that Mantine uses.

import { cleanup, configure } from "@testing-library/react";
import { afterEach } from "vitest";

// The first test of a file also loads its route's code, which on a busy machine
// takes longer than the default second.
configure({ asyncUtilTimeout: 5000 });

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

Object.defineProperty(window, "matchMedia", {
  writable: true,
  // Never matches: tests see the narrowest layout's media queries as false.
  value: (query: string) =>
    ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      dispatchEvent: () => false,
    }) as unknown as MediaQueryList,
});

class ResizeObserverStub {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}
window.ResizeObserver = ResizeObserverStub;

window.HTMLElement.prototype.scrollIntoView = () => undefined;

window.scrollTo = () => undefined;

/** An event stream that stays silent; tests send on it with `sendEvent`. */
export class EventSourceStub {
  static readonly CLOSED = 2;
  static open = new Set<EventSourceStub>();
  readyState = 1;
  onmessage: ((message: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string) {
    EventSourceStub.open.add(this);
  }
  close(): void {
    this.readyState = EventSourceStub.CLOSED;
    EventSourceStub.open.delete(this);
  }
}
window.EventSource = EventSourceStub as unknown as typeof EventSource;

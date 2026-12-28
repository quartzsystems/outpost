// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { act } from "@testing-library/react";
import type { Schemas } from "../api/client";
import { EventSourceStub } from "./setup";

/** Sends `event` on every open event stream; returns how many there are. */
export function sendEvent(event: Schemas["DeviceStreamEvent"]): number {
  act(() => {
    for (const source of EventSourceStub.open) {
      source.onmessage?.({ data: JSON.stringify(event) });
    }
  });
  return EventSourceStub.open.size;
}

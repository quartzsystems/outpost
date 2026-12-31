// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ADA, renderApp, signIn } from "../test/render";
import { addressError, nameFor, newCommunicator } from "./communicatorWords";
import type { CommunicatorPolicy, SavePolicy } from "./queries";

vi.mock("../api/client", () => import("../test/apiMock"));

const FRONT: CommunicatorPolicy = {
  id: "0192f0c4-0000-7000-8000-0000000000fa",
  short_id: 300000010,
  name: "Front desks",
  description: "",
  version: 1,
  is_default: false,
  is_built_in: false,
  kind: "communicator",
  ...newCommunicator(),
  icon_url: null,
  packages: [],
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};
const PAGE = `/policies/${String(FRONT.short_id)}`;

beforeEach(() => {
  resetApi();
  signIn(ADA);
  respond("GET", "/api/v1/rmm/policies", 200, { items: [FRONT] });
  respond("GET", "/api/v1/rmm/policies/{id}", 200, FRONT);
});

/** By label: finding by role takes long on a page of so many fields. */
const field = (label: RegExp | string) =>
  screen.getByLabelText<HTMLInputElement>(label, { selector: "input, textarea" });

describe("a Communicator policy", () => {
  it("is made with nothing shown and nothing asked", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("POST", "/api/v1/rmm/policies", (body) => {
      sent = body as SavePolicy;
      return result(201, FRONT);
    });
    renderApp("/policies");
    await screen.findByRole("table", { name: "Policies" });
    await user.click(screen.getByRole("button", { name: "Add Policy" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Policy" }));
    await user.click(dialog.getByRole("combobox", { name: "Type" }));
    await user.click(await screen.findByRole("option", { name: "Communicator" }));
    await user.type(dialog.getByLabelText("Name"), "Front desks");
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(sent).toEqual({
        name: "Front desks",
        description: "",
        kind: "communicator",
        ...newCommunicator(),
      });
    });
  });

  it("shows beside the settings what they look like, and saves them", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("PUT", "/api/v1/rmm/policies/{id}", (body) => {
      sent = body as SavePolicy;
      return result(200, { ...FRONT, ...sent, version: 2 });
    });
    renderApp(PAGE);
    const preview = within(await screen.findByRole("complementary", { name: "Preview" }));
    const part = (name: string) => within(preview.getByRole("group", { name }));
    expect(part("Tray Menu").getByText("No icon in the tray.")).toBeTruthy();
    expect(part("Question").getByText("Sessions start without a question.")).toBeTruthy();
    expect(part("Banner").getByText("Alex Example is connected")).toBeTruthy();

    await user.click(field(/^Show Tray Icon/));
    await user.clear(field(/^Displayed Name/));
    await user.type(field(/^Displayed Name/), "Help for {{device}");
    expect(part("Tray Menu").getByText("Help for Front Desk")).toBeTruthy();
    await user.click(field(/^Contact/));
    await user.type(field("Contact Text"), "Call 100");
    expect(part("Tray Menu").getByText("Call 100")).toBeTruthy();
    await user.click(field(/^About This Device/));
    expect(part("Tray Menu").queryByText("About This Device")).toBeNull();

    await user.click(field("Ask For Permission"));
    await user.click(await screen.findByRole("option", { name: "Always" }));
    expect(part("Question").getByText(/^Alex Example would like to see/)).toBeTruthy();
    expect(part("Question").getByText("Denied in 30 seconds")).toBeTruthy();
    await user.click(field(/^Show Who Is Connected/));
    await user.click(field(/^Person May End/));
    expect(part("Banner").getByText("A technician is connected")).toBeTruthy();
    expect(part("Banner").getByText("End Session")).toBeTruthy();

    // A link has to be one before it is saved.
    await user.click(screen.getByText("Add Link"));
    await user.type(field("Label of link 1"), "Portal");
    await user.click(screen.getByText("Save"));
    expect(await screen.findByText("Enter an https:// address.")).toBeTruthy();
    expect(sent).toBeUndefined();
    await user.type(field("Address of link 1"), "help.example.com");
    await user.click(screen.getByText("Save"));
    expect(await screen.findByText("Saved")).toBeTruthy();
    if (sent?.kind !== "communicator") throw new Error("another kind was sent");
    expect(sent.tray).toEqual({
      show: true,
      name: "Help for {device}",
      about: false,
      contact: true,
      contact_text: "Call 100",
      links: [{ label: "Portal", url: "https://help.example.com" }],
      session_status: true,
    });
    expect(sent.sessions).toMatchObject({ ask: "always", show_who: false, may_end: true });
  });

  it("takes a picture as its icon, and gives Outpost's back", async () => {
    const user = userEvent.setup();
    const url = "/api/v1/rmm/policies/x/icon?v=1";
    let own = false;
    respondWith("GET", "/api/v1/rmm/policies/{id}", () =>
      result(200, { ...FRONT, icon_url: own ? url : null }),
    );
    let sent: unknown;
    respondWith("PUT", "/api/v1/rmm/policies/{id}/icon", (body) => {
      own = true;
      sent = body;
      return result(200, { ...FRONT, icon_url: url });
    });
    respondWith("DELETE", "/api/v1/rmm/policies/{id}/icon", () => {
      own = false;
      return result(200, FRONT);
    });
    const { container } = renderApp(PAGE);
    await screen.findByRole("img", { name: "Outpost's icon" });
    const input = container.querySelector<HTMLInputElement>('input[type="file"]');
    if (input === null) throw new Error("no file input");
    const large = new File([new Uint8Array(256 * 1024 + 1)], "a.png", { type: "image/png" });
    await user.upload(input, large);
    expect(await screen.findByText("Choose a picture of at most 256 KB.")).toBeTruthy();
    const small = new File(["<svg/>"], "a.svg", { type: "image/svg+xml" });
    await user.upload(input, small);
    expect(await screen.findByRole("img", { name: "The policy's icon" })).toBeTruthy();
    expect(sent).toBe(small);
    await user.click(screen.getByText("Use Outpost’s"));
    expect(await screen.findByRole("img", { name: "Outpost's icon" })).toBeTruthy();
  });
});

describe("Communicator words", () => {
  it("fill in names, and know an address", () => {
    expect(nameFor("{company}: {device}", "{device}", "PC")).toBe("{device}: PC");
    expect(addressError("https://a.example/b?c")).toBeNull();
    for (const wrong of ["", "https://", "http://a", "https://a b", "https://a@b"]) {
      expect(addressError(wrong)).not.toBeNull();
    }
  });
});

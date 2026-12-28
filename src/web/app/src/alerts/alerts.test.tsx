// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Schemas } from "../api/client";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, OFFICE } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, GRACE, companyPage, renderApp, signIn } from "../test/render";

vi.mock("../api/client", () => import("../test/apiMock"));

type AlertView = Schemas["AlertView"];

function alert(n: number, check: string, over: Partial<AlertView> = {}): AlertView {
  return {
    id: `0192f0c4-0000-7000-8000-0000000000e${String(n)}`,
    check,
    severity: "critical",
    subject: "",
    message: `${check} says so`,
    device: { id: "d1", short_id: 200000001, name: "web-1" },
    company: { id: ACME.id, short_id: ACME.short_id, name: ACME.name },
    site: OFFICE,
    policy: { id: "p1", name: "Default" },
    opened_at: "2026-03-04T05:06:00Z",
    acknowledged_at: null,
    acknowledged_by: null,
    closed_at: null,
    closed_by: null,
    close_reason: null,
    ...over,
  };
}

const DISK = alert(1, "System volume nearly full");
const CPU = alert(2, "High CPU usage", { severity: "warning" });

let alerts: AlertView[];
let queries: Record<string, unknown>[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  alerts = [DISK, CPU];
  queries = [];
  respondWith("GET", "/api/v1/rmm/alerts", (_body, request) => {
    const query = request.params?.query ?? {};
    queries.push(query);
    const all = alerts.filter((a) => (a.closed_at === null) === (query.status === "open"));
    const items = all.filter((a) =>
      a.check.toLowerCase().includes(typeof query.q === "string" ? query.q : ""),
    );
    return result(200, { items, matching: items.length, total: all.length });
  });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, {
    ...ACME,
    primary_site: null,
  });
});

const counts = () => screen.getByRole("group", { name: "Counts" }).textContent;
const table = async () => within(await screen.findByRole("table", { name: "Alerts" }));

describe("Alerts", () => {
  it("lists open alerts, searches them, and shows closed ones apart", async () => {
    const user = userEvent.setup();
    renderApp("/alerts");
    const t = await table();
    expect(
      t
        .getAllByRole("columnheader")
        .map(
          (h) =>
            h.querySelector("button")?.getAttribute("aria-label") ??
            h.getAttribute("aria-label") ??
            h.textContent,
        ),
    ).toEqual([
      "Select",
      "Severity",
      "Alert",
      "Message",
      "Device",
      "Company",
      "Site",
      "Opened",
      "Acknowledged By",
    ]);
    expect(counts()).toBe("Total 2Filtered 0Selected 0");
    expect(t.getByRole("img", { name: "Critical" })).toBeTruthy();
    expect(t.getByRole("img", { name: "Warning" })).toBeTruthy();
    expect(t.getAllByRole("link", { name: "web-1" })[0]?.getAttribute("href")).toBe(
      "/devices/200000001",
    );

    await user.type(screen.getByLabelText("Search alerts"), "cpu");
    await waitFor(() => {
      expect(counts()).toBe("Total 2Filtered 1Selected 0");
    });
    await user.clear(screen.getByLabelText("Search alerts"));

    alerts = [
      {
        ...DISK,
        closed_at: "2026-03-05T00:00:00Z",
        closed_by: "Ada",
        close_reason: "by_hand",
      },
    ];
    await user.click(screen.getByRole("tab", { name: "Closed" }));
    expect(await screen.findByText("By Ada")).toBeTruthy();
    expect(queries.at(-1)).toMatchObject({
      status: "closed",
      sort: "opened",
      order: "desc",
    });
  });

  it("acknowledges and closes the selected ones", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    for (const deed of ["acknowledge", "close"]) {
      respondWith("POST", `/api/v1/rmm/alerts/${deed}`, (body) => {
        sent.push([deed, body]);
        return result(200, []);
      });
    }
    renderApp("/alerts");
    const t = await table();
    const manage = async (item: string) => {
      await user.click(screen.getByRole("button", { name: "Manage" }));
      await user.click(await screen.findByRole("menuitem", { name: item }));
    };
    await user.click(t.getByRole("checkbox", { name: /Select High CPU usage/ }));
    await manage("Acknowledge");
    await waitFor(() => {
      expect(counts()).toBe("Total 2Filtered 0Selected 0");
    });
    await user.click(t.getByRole("checkbox", { name: "Select all shown" }));
    await manage("Close");
    await waitFor(() => {
      expect(sent).toEqual([
        ["acknowledge", { ids: [CPU.id] }],
        ["close", { ids: [DISK.id, CPU.id] }],
      ]);
    });
  });

  it("shows changes as they come", async () => {
    renderApp("/alerts");
    const t = await table();
    const seen = {
      ...CPU,
      acknowledged_at: "2026-03-05T00:00:00Z",
      acknowledged_by: "Grace",
    };
    alerts = [DISK, seen];
    sendEvent({ type: "alert", alert: seen });
    expect(await t.findByText("Grace")).toBeTruthy();
    const added = alert(3, "Server offline");
    alerts = [added, DISK, seen];
    sendEvent({ type: "alert", alert: added });
    expect(await t.findByText("Server offline")).toBeTruthy();
    alerts = [];
    sendEvent({
      type: "alert",
      alert: { ...added, closed_at: "2026-03-05T00:00:00Z" },
    });
    expect(await screen.findByText("No open alerts.")).toBeTruthy();
  });

  it("is only to look at for users who may not manage them", async () => {
    signIn(GRACE);
    renderApp("/alerts");
    await table();
    expect(screen.queryByRole("button", { name: "Manage" })).toBeNull();
  });

  it("shows a company's own, without the company", async () => {
    renderApp(`/companies/${String(ACME.short_id)}/alerts`);
    const t = await table();
    expect(t.queryByRole("columnheader", { name: /Company/ })).toBeNull();
    expect(queries.at(-1)).toMatchObject({ company_id: ACME.id });
  });
});

describe("Settings, Alerts", () => {
  it("saves recipients, severities and how long history stays", async () => {
    const user = userEvent.setup();
    let sent: unknown;
    respond("GET", "/api/v1/rmm/alert-settings", 200, {
      recipients: [],
      severities: ["critical"],
      history_days: 30,
    });
    respond("GET", "/api/v1/settings/email", 200, { enabled: false });
    respondWith("PUT", "/api/v1/rmm/alert-settings", (body) => {
      sent = body;
      return result(200, body);
    });
    renderApp("/settings/alerts");
    expect(await screen.findByText(/Outpost sends no email yet/)).toBeTruthy();
    const recipients = screen.getByRole("combobox", { name: "Recipients" });
    await user.type(recipients, "nobody{Enter}");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("nobody is not an email address.")).toBeTruthy();
    await user.type(recipients, "{Backspace}ops@example.com{Enter}");
    await user.click(screen.getByRole("checkbox", { name: "Warning" }));
    const days = screen.getByLabelText("Keep Measurements For");
    await user.clear(days);
    await user.type(days, "60");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(sent).toEqual({
      recipients: ["ops@example.com"],
      severities: ["critical", "warning"],
      history_days: 60,
    });
  });
});

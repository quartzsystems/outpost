// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ADA, GRACE, renderApp, signIn } from "../test/render";
import type { EndpointPolicy, SavePolicy, UpdatePolicy, UpdateSchedule } from "./queries";
import { newUpdateSettings, nextDays, updateScheduleText } from "./updateWords";
import { describeCheck, newId } from "./words";

vi.mock("../api/client", () => import("../test/apiMock"));

const POLICY = "0192f0c4-0000-7000-8000-0000000000f";

function policy(n: number, name: string, over: Partial<EndpointPolicy> = {}): EndpointPolicy {
  return {
    id: `${POLICY}${String(n)}`,
    short_id: 300000000 + n,
    name,
    description: "",
    version: 1,
    is_default: false,
    is_built_in: false,
    monitoring: {
      email: true,
      checks: [
        {
          id: "0192f0c4-0000-7000-8000-0000000000c1",
          name: "High CPU usage",
          severity: "warning",
          enabled: true,
          kind: "cpu",
          percent: 90,
          minutes: 15,
        },
      ],
    },
    remote_access: true,
    kind: "endpoint",
    scripts: true,
    terminal: true,
    packages: [],
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    ...over,
  };
}

const DEFAULT = policy(1, "Default", { is_default: true, is_built_in: true });
const SERVERS = policy(2, "Servers", {
  description: "For the machine room",
  packages: [{ id: "0192f0c4-0000-7000-8000-0000000000e1", short_id: 400000001, name: "Office" }],
});
const LAPTOPS: UpdatePolicy = {
  id: `${POLICY}3`,
  short_id: 300000003,
  name: "Laptops",
  description: "",
  version: 1,
  is_default: false,
  is_built_in: false,
  kind: "desktop_updates",
  updates: newUpdateSettings(false),
  packages: [],
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};
const ALL = [DEFAULT, SERVERS, LAPTOPS];

/** What was sent, as an Endpoint policy. */
const asEndpoint = (sent: SavePolicy | undefined) =>
  sent?.kind === "endpoint" ? sent : undefined;

beforeEach(() => {
  resetApi();
  signIn(ADA);
  respond("GET", "/api/v1/rmm/policies", 200, { items: ALL });
  respondWith("GET", "/api/v1/rmm/policies/{id}", (_body, request) => {
    const found = ALL.find((p) => String(p.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
  });
});

describe("Policies", () => {
  it("lists them with their use, and copies one into a new one", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("POST", "/api/v1/rmm/policies", (body) => {
      sent = body as SavePolicy;
      return result(201, SERVERS);
    });
    const { router } = renderApp("/policies");
    const table = within(await screen.findByRole("table", { name: "Endpoint Policies" }));
    const row = within(table.getByRole("link", { name: "Servers" }).closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent)).toEqual([
      "Servers",
      "For the machine room",
      "Office",
    ]);
    expect(table.queryByText("Laptops")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Add" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Endpoint Policy" }));
    await user.type(dialog.getByLabelText("Name"), "Desktops");
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/policies/${String(SERVERS.short_id)}`);
    });
    expect(sent).toMatchObject({
      name: "Desktops",
      remote_access: true,
      kind: "endpoint",
    });
    const [copy] = asEndpoint(sent)?.monitoring.checks ?? [];
    expect(copy?.name).toBe("High CPU usage");
    expect(copy?.id).not.toBe(DEFAULT.monitoring.checks[0]?.id);
  });

  it("edits a policy's checks and shows the packages that hold it", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("PUT", "/api/v1/rmm/policies/{id}", (body) => {
      sent = body as SavePolicy;
      return result(200, { ...SERVERS, ...sent, version: 2 });
    });
    renderApp(`/policies/${String(SERVERS.short_id)}`);
    const checks = within(await screen.findByRole("table", { name: "Checks" }));
    expect(checks.getByText("Above 90% for 15 minutes")).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Patching" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "Add Check" }));
    let dialog = within(await screen.findByRole("dialog", { name: "Add Check" }));
    await user.click(dialog.getByRole("combobox", { name: "Check" }));
    await user.click(await screen.findByRole("option", { name: "Disk Space" }));
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(await dialog.findByText("Enter a name.")).toBeTruthy();
    await user.type(dialog.getByLabelText("Name"), "Nearly full");
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(await checks.findByText("Any volume under 10% free")).toBeTruthy();

    await user.click(checks.getByRole("button", { name: "Edit High CPU usage" }));
    dialog = within(await screen.findByRole("dialog", { name: "Edit Check" }));
    const minutes = dialog.getByLabelText("For Minutes");
    await user.clear(minutes);
    await user.type(minutes, "5");
    await user.click(dialog.getByRole("button", { name: "Done" }));
    expect(await checks.findByText("Above 90% for 5 minutes")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(asEndpoint(sent)?.monitoring.checks).toMatchObject([
      { id: SERVERS.monitoring.checks[0]?.id, kind: "cpu", minutes: 5 },
      {
        kind: "disk",
        name: "Nearly full",
        free: 10,
        unit: "percent",
        volumes: "all",
      },
    ]);

    await user.click(screen.getByRole("tab", { name: "Packages" }));
    expect(await screen.findByRole("link", { name: "Office" })).toBeTruthy();
  });

  it("offers neither deleting nor changing what may not be", async () => {
    renderApp(`/policies/${String(DEFAULT.short_id)}`);
    await screen.findByRole("table", { name: "Checks" });
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Make Default" })).toBeNull();
  });

  it("is only to read without the permission, or without every company", async () => {
    signIn({ ...GRACE, role: "manager", all_companies: false });
    renderApp(`/policies/${String(SERVERS.short_id)}`);
    await screen.findByRole("table", { name: "Checks" });
    for (const name of ["Save", "Add Check", "Delete", "Make Default"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });

  it("adds an update policy with the usual settings on its own tab", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("POST", "/api/v1/rmm/policies", (body) => {
      sent = body as SavePolicy;
      return result(201, LAPTOPS);
    });
    const { router } = renderApp("/policies");
    await user.click(await screen.findByRole("tab", { name: "Server Updates" }));
    expect(await screen.findByText("There are no Server Updates policies yet.")).toBeTruthy();
    expect(router.state.location.search).toEqual({ kind: "server_updates" });
    await user.click(screen.getByRole("button", { name: "Add" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Server Updates Policy" }));
    await user.type(dialog.getByLabelText("Name"), "Machines");
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(sent).toEqual({
        name: "Machines",
        description: "",
        kind: "server_updates",
        updates: newUpdateSettings(true),
      });
    });
  });

  it("changes what an update policy says", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("PUT", "/api/v1/rmm/policies/{id}", (body) => {
      sent = body as SavePolicy;
      return result(200, { ...LAPTOPS, ...sent, version: 2 });
    });
    renderApp(`/policies/${String(LAPTOPS.short_id)}`);
    // By label: finding by role takes long on a page of so many fields.
    const field = (label: RegExp) =>
      screen.getByLabelText<HTMLInputElement>(label, { selector: "input" });
    await screen.findByLabelText(/^Auto Update/);
    const auto = field(/^Auto Update/);
    // Shown, but not to change while automation is off.
    expect(auto.disabled).toBe(true);
    await user.click(field(/^Enable Update Automation/));
    expect(auto.disabled).toBe(false);

    await user.click(field(/^Mode of Drivers/));
    await user.click(await screen.findByRole("option", { name: "Deploy" }));
    await user.click(field(/^Schedule of Drivers/));
    await user.click(await screen.findByRole("option", { name: "Its own schedule" }));
    await user.click(screen.getByLabelText("Change the schedule of Drivers"));
    const dialog = within(await screen.findByRole("dialog", { name: "Schedule of Drivers" }));
    await user.click(dialog.getByRole("combobox", { name: "Repeats" }));
    await user.click(await screen.findByRole("option", { name: "Every month, on a weekday" }));
    expect(
      dialog.getByText(/^Every month on the second Tuesday, 01:00 to 04:00\. Next: /),
    ).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Done" }));

    await user.click(screen.getByText("Save"));
    expect(await screen.findByText("Saved")).toBeTruthy();
    if (sent?.kind !== "desktop_updates") throw new Error("another kind was sent");
    expect(sent.updates.automation).toBe(true);
    expect(sent.updates.rules[3]).toEqual({
      classification: "drivers",
      mode: "deploy",
      schedule: {
        repeat: { kind: "monthly_on_weekday", which: "second", weekday: "tuesday", days_after: 0 },
        from: "01:00",
        to: "04:00",
      },
    });
  });
});

describe("an update schedule in words", () => {
  it("says when it is due, and the next days", () => {
    const at = (repeat: UpdateSchedule["repeat"], from = "01:00", to = "04:00") => ({
      repeat,
      from,
      to,
    });
    const next = (s: UpdateSchedule, now: Date) =>
      nextDays(s, 3, now).map((d) => `${String(d.getMonth() + 1)}/${String(d.getDate())}`);
    const sunday = at({ kind: "weekly", days: ["sunday"] });
    expect(updateScheduleText(sunday)).toBe("Every Sunday, 01:00 to 04:00");
    // The 1st of March 2026 is a Sunday; its span has begun.
    expect(next(sunday, new Date(2026, 2, 1, 2))).toEqual(["3/8", "3/15", "3/22"]);
    expect(next(sunday, new Date(2026, 2, 1, 0))).toEqual(["3/1", "3/8", "3/15"]);

    const late = at({ kind: "daily" }, "22:00", "02:00");
    expect(updateScheduleText(late)).toBe("Every day, 22:00 to 02:00 the next day");
    const day31 = at({ kind: "monthly_on_day", day: 31 });
    expect(next(day31, new Date(2026, 1, 1, 0))).toEqual(["2/28", "3/31", "4/30"]);

    const after = at({
      kind: "monthly_on_weekday",
      which: "second",
      weekday: "tuesday",
      days_after: 3,
    });
    expect(updateScheduleText(after)).toBe(
      "Every month on the second Tuesday plus 3 days, 01:00 to 04:00",
    );
    expect(next(after, new Date(2026, 2, 1))).toEqual(["3/13", "4/17", "5/15"]);
    const last = at({
      kind: "monthly_on_weekday",
      which: "last",
      weekday: "friday",
      days_after: 0,
    });
    expect(next(last, new Date(2026, 2, 1))).toEqual(["3/27", "4/24", "5/29"]);
  });
});

describe("a check in words", () => {
  const common = {
    id: "c",
    name: "C",
    severity: "warning",
    enabled: true,
  } as const;
  it("says when it fails", () => {
    expect(
      describeCheck({
        ...common,
        kind: "disk",
        free: 20,
        unit: "gigabytes",
        volumes: "named",
        names: ["D:", "/srv"],
      }),
    ).toBe("D:, /srv under 20 GB free");
    expect(
      describeCheck({
        ...common,
        kind: "service",
        windows: "Spooler",
        linux: null,
      }),
    ).toBe("Spooler (Windows) not running for 2 minutes");
    expect(
      describeCheck({
        ...common,
        kind: "offline",
        minutes: 1,
        devices: "servers",
      }),
    ).toBe("A server not connected for 1 minute");
    expect(describeCheck({ ...common, kind: "updates_missing", days: 14 })).toBe(
      "An update missing for 14 days",
    );
    expect(describeCheck({ ...common, kind: "restart_pending", days: 1 })).toBe(
      "A restart pending for 1 day",
    );
  });
  it("gets an id of its own", () => {
    expect(newId()).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
  });
});

// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { queryKeys } from "../api/queryKeys";
import { api, respond, respondWith, resetApi, result } from "../test/apiMock";
import { ADA, GRACE, company, renderApp, signIn } from "../test/render";

vi.mock("../api/client", () => import("../test/apiMock"));

beforeEach(() => {
  resetApi();
  respond("GET", "/api/v1/settings/security", 200, {
    require_mfa: false,
    password_policy: {
      min_length: 12,
      require_uppercase: false,
      require_lowercase: false,
      require_digit: false,
      require_symbol: false,
    },
  });
  respond("GET", "/api/v1/users", 200, []);
  respond("GET", "/api/v1/password-policy", 200, {
    min_length: 12,
    require_uppercase: false,
    require_lowercase: false,
    require_digit: false,
    require_symbol: false,
  });
});

async function settingsNav() {
  return within(await screen.findByRole("navigation", { name: "Settings" }));
}

async function mainNav() {
  return within(await screen.findByRole("navigation", { name: "Sidebar" }));
}

describe("header", () => {
  it("is a header landmark with the logo linking home", async () => {
    signIn(GRACE);
    renderApp("/clients");
    const header = await screen.findByRole("banner");
    expect(header.tagName).toBe("HEADER");
    const brand = within(header).getByRole("link", { name: "Outpost home" });
    expect(brand.getAttribute("href")).toBe("/dashboard");
    // The full logo from sm up, the mark alone below.
    const logos = [...brand.querySelectorAll("img")].map((img) => img.getAttribute("src") ?? "");
    expect(logos).toHaveLength(2);
    expect(logos.some((src) => src.includes("outpost-logo-on-dark"))).toBe(true);
  });

  it("has no navigation of its own: the sidebar holds it all", async () => {
    signIn(ADA);
    renderApp("/clients");
    const header = await screen.findByRole("banner");
    expect(within(header).queryByRole("navigation")).toBeNull();
    expect(within(header).getAllByRole("link")).toHaveLength(1);
    const nav = await mainNav();
    expect(
      nav
        .getAllByRole("button", { expanded: true })
        .map((b) => b.textContent)
        .filter((name) => name !== ""),
    ).toEqual(["Clients", "Endpoints", "Automations", "Patching", "Settings"]);
    expect(nav.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href")])).toEqual([
      ["Dashboard", "/dashboard"],
      ["Clients", "/clients"],
      ["Devices", "/devices"],
      ["Groups", "/groups"],
      ["Policies", "/policies"],
      ["Packages", "/packages"],
      ["Alerts", "/alerts"],
      ["Tasks", "/tasks"],
      ["Scheduled Tasks", "/scheduled-tasks"],
      ["Task History", "/task-history"],
      ["Updates", "/updates"],
      ["Update History", "/update-history"],
      ["Exclusions", "/exclusions"],
      ["Settings", "/settings"],
    ]);
  });

  it("opens the sidebar from the menu button, until a link is followed", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    renderApp("/clients");
    const nav = await mainNav();
    await user.click(screen.getByRole("button", { name: "Open menu" }));
    expect(screen.getByRole("button", { name: "Close menu" }).getAttribute("aria-expanded")).toBe(
      "true",
    );
    await user.click(nav.getByRole("link", { name: "Alerts" }));
    expect(await screen.findByRole("button", { name: "Open menu" })).toBeTruthy();
  });

  it("leaves Settings out for a member", async () => {
    signIn(GRACE);
    renderApp("/clients");
    const nav = await mainNav();
    expect(nav.getAllByRole("link").map((link) => link.textContent)).toEqual([
      "Dashboard",
      "Clients",
      "Devices",
      "Groups",
      "Policies",
      "Packages",
      "Alerts",
      "Tasks",
      "Scheduled Tasks",
      "Task History",
      "Updates",
      "Update History",
      "Exclusions",
    ]);
    expect(nav.queryByRole("button", { name: "Settings" })).toBeNull();
  });

  it("shows the first and last name joined, with an accessible name", async () => {
    signIn(ADA);
    renderApp("/clients");
    const button = await screen.findByRole("button", { name: "Ada Lovelace" });
    expect(within(button).getByText("Ada Lovelace")).toBeTruthy();
  });

  it("marks the entry of the current page, and moves the mark when another is followed", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    const { router } = renderApp("/clients");
    const nav = await mainNav();
    const current = () =>
      nav
        .getAllByRole("link")
        .flatMap((a) => (a.getAttribute("aria-current") ? [a.textContent] : []));
    expect(current()).toEqual(["Clients"]);
    await user.click(nav.getByRole("link", { name: "Settings" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/settings/users");
    });
    expect(current()).toEqual(["Settings"]);
    await waitFor(() => {
      expect(document.title).toBe("Users — Outpost");
    });
  });

  it("shows the company's sidebar inside one, with the way back", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    respond("GET", "/api/v1/companies/{id}", 200, {
      ...company("0192f0c4-0000-7000-8000-0000000000a1", "Acme"),
      primary_site: null,
    });
    const { router } = renderApp("/companies/123/devices");
    expect(await screen.findByRole("heading", { level: 1, name: "Acme" })).toBeTruthy();
    const nav = await mainNav();
    expect(nav.queryByRole("link", { name: "Dashboard" })).toBeNull();
    const back = nav.getByRole("link", { name: "All Companies" });
    expect(back.getAttribute("aria-current")).toBeNull();
    await user.click(back);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/clients");
    });
  });
});

describe("sign out", () => {
  it("opens Settings on its first page, and for administrators only", async () => {
    signIn(ADA);
    const { unmount } = renderApp("/settings");
    await screen.findByRole("heading", { level: 1, name: "Users" });
    expect(
      (await settingsNav()).getByRole("link", { name: "Users" }).getAttribute("aria-current"),
    ).toBe("page");
    unmount();

    signIn(GRACE);
    renderApp("/settings");
    expect(await screen.findByRole("heading", { name: "Not authorized" })).toBeTruthy();
  });

  it("lists the settings pages beside them, and each one opens", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    respond("GET", "/api/v1/company-types", 200, []);
    respond("GET", "/api/v1/company-statuses", 200, []);
    respond("GET", "/api/v1/rmm/task-settings", 200, { output_days: 90 });
    const { router } = renderApp("/settings/general");
    await screen.findByRole("heading", { level: 1, name: "General" });
    const sidebar = await settingsNav();
    const pages = [
      ["Users", "/settings/users"],
      ["Roles", "/settings/roles"],
      ["Groups", "/settings/groups"],
      ["Activity Logs", "/settings/activity-logs"],
      ["Import Data", "/settings/import"],
      ["Export Data", "/settings/export"],
      ["General", "/settings/general"],
      ["Alerts", "/settings/alerts"],
      ["Tasks", "/settings/tasks"],
      ["Company Sidebar", "/settings/company-sidebar"],
      ["Company Types", "/settings/company-types"],
      ["Company Statuses", "/settings/company-statuses"],
    ];
    expect(
      sidebar.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href")]),
    ).toEqual(pages);
    for (const [name, path] of pages) {
      await user.click(sidebar.getByRole("link", { name }));
      expect(await screen.findByRole("heading", { level: 1, name })).toBeTruthy();
      expect(router.state.location.pathname).toBe(path);
      expect(sidebar.getByRole("link", { name }).getAttribute("aria-current")).toBe("page");
      expect(document.title).toBe(`${name ?? ""} — Outpost`);
      const crumbs = within(screen.getByRole("navigation", { name: "Breadcrumb" }));
      expect(crumbs.getAllByRole("link").map((a) => a.textContent)).toEqual(["Settings", name]);
    }
  });

  it("shows breadcrumbs that link to each level", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    const { router } = renderApp("/clients");
    const bar = () => within(screen.getByRole("navigation", { name: "Breadcrumb" }));
    await screen.findByRole("heading", { level: 1, name: "Companies" });
    expect(
      bar()
        .getAllByRole("link")
        .map((a) => a.textContent),
    ).toEqual(["Clients"]);

    await router.navigate({ to: "/settings/general" });
    await screen.findByRole("heading", { level: 1, name: "General" });
    const [settings, general] = bar().getAllByRole("link");
    expect([settings?.textContent, settings?.getAttribute("href")]).toEqual([
      "Settings",
      "/settings",
    ]);
    expect([general?.textContent, general?.getAttribute("href")]).toEqual([
      "General",
      "/settings/general",
    ]);
    expect(general?.getAttribute("aria-current")).toBe("page");
    expect(settings?.getAttribute("aria-current")).toBeNull();

    // The Settings crumb works, and opens the section's first page.
    await router.navigate({ to: "/clients" });
    await screen.findByRole("heading", { level: 1, name: "Companies" });
    await router.navigate({ to: "/settings/general" });
    await screen.findByRole("heading", { level: 1, name: "General" });
    await user.click(bar().getByRole("link", { name: "Settings" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/settings/users");
    });
  });

  it("shows the profile picture, or the default one without it", async () => {
    const url = `/api/v1/users/${ADA.id}/avatar?v=1`;
    signIn({ ...ADA, avatar_url: url });
    const { unmount } = renderApp("/clients");
    const button = await screen.findByRole("button", { name: "Ada Lovelace" });
    expect(button.querySelector("img")?.getAttribute("src")).toBe(url);
    unmount();

    signIn(ADA);
    renderApp("/clients");
    const plain = await screen.findByRole("button", { name: "Ada Lovelace" });
    expect(plain.querySelector("img")).toBeNull();
    // The default picture: the filled silhouette.
    expect(
      plain.querySelector(".mantine-Avatar-placeholder .tabler-icon-user-filled"),
    ).not.toBeNull();
  });

  it("ends the session, clears the cache and goes to the login page for good", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    respond("POST", "/api/v1/auth/logout", 204);
    const { router, queryClient } = renderApp("/clients");
    await mainNav();
    await router.navigate({ to: "/clients" });
    await screen.findByRole("heading", { name: "Companies" });

    await user.click(screen.getByRole("button", { name: "Ada Lovelace" }));
    const item = await screen.findByRole("menuitem", { name: "Sign out" });
    // Name and email head the menu, for narrow screens where the button shows only the icon.
    const menu = within(item.closest("[role=menu]") as HTMLElement);
    expect(menu.getByText("Ada Lovelace")).toBeTruthy();
    expect(menu.getByText("ada@example.com")).toBeTruthy();
    signIn(null);
    await user.click(item);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/login");
    });
    expect(api.POST).toHaveBeenCalledWith("/api/v1/auth/logout");
    expect(queryClient.getQueryData(queryKeys.session)).toBeNull();
    expect(await screen.findByLabelText("Email")).toBeTruthy();
    expect(screen.queryByRole("banner")).toBeNull();

    // Back does not reveal the app.
    router.history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/login");
    });
    expect(screen.queryByRole("navigation", { name: "Sidebar" })).toBeNull();
  });

  it("changes the password in Account Settings, with a code when two-factor is on", async () => {
    const user = userEvent.setup();
    signIn({ ...ADA, mfa_enabled: true });
    let sent: unknown;
    respondWith("POST", "/api/v1/me/password", (body) => {
      sent = body;
      return result(204);
    });
    const { router } = renderApp("/clients");
    await mainNav();
    await user.click(screen.getByRole("button", { name: "Ada Lovelace" }));
    await user.click(await screen.findByRole("menuitem", { name: "Account Settings" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Account Settings" })).toBeTruthy();
    expect(router.state.location.pathname).toBe("/account");
    const page = screen;
    await user.click(page.getByRole("button", { name: "Change Password" }));
    expect(page.getByText("Enter your current password.")).toBeTruthy();
    expect(page.getByText("Enter a code from your authenticator app.")).toBeTruthy();

    await user.type(page.getByLabelText("Current password"), "old password");
    await user.type(page.getByLabelText("New password"), "too short");
    await user.type(page.getByLabelText("Repeat new password"), "different");
    await user.type(page.getByLabelText("Authentication code"), "123456");
    await user.click(page.getByRole("button", { name: "Change Password" }));
    expect(page.getByText("Use at least 12 characters.")).toBeTruthy();
    expect(page.getByText("The passwords do not match.")).toBeTruthy();
    expect(sent).toBeUndefined();

    await user.clear(page.getByLabelText("New password"));
    await user.type(page.getByLabelText("New password"), "a brand new password");
    await user.clear(page.getByLabelText("Repeat new password"));
    await user.type(page.getByLabelText("Repeat new password"), "a brand new password");
    await user.click(page.getByRole("button", { name: "Change Password" }));
    expect(await screen.findByText("Your password was changed.")).toBeTruthy();
    // A fresh form, empty.
    expect(screen.getByLabelText<HTMLInputElement>("Current password").value).toBe("");
    expect(sent).toEqual({
      current_password: "old password",
      new_password: "a brand new password",
      code: "123456",
    });
  });

  it("says when the current password is wrong", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    respond("POST", "/api/v1/me/password", 401, { code: "invalid_credentials" });
    const { router } = renderApp("/account");
    const page = within(await screen.findByRole("main"));
    expect(await page.findByRole("heading", { level: 1, name: "Account Settings" })).toBeTruthy();
    expect(page.queryByLabelText("Authentication code")).toBeNull();
    await user.type(page.getByLabelText("Current password"), "wrong password");
    await user.type(page.getByLabelText("New password"), "a brand new password");
    await user.type(page.getByLabelText("Repeat new password"), "a brand new password");
    await user.click(page.getByRole("button", { name: "Change Password" }));
    expect(await page.findByText("Incorrect password.")).toBeTruthy();
    expect(router.state.location.pathname).toBe("/account");
  });

  it("lists the user's sessions and signs out another one", async () => {
    const user = userEvent.setup();
    signIn(ADA);
    const here = {
      id: "0192f0c4-0000-7000-8000-0000000000e1",
      created_at: "2026-03-04T05:06:00Z",
      last_seen_at: "2026-03-04T06:00:00Z",
      ip: "192.0.2.10",
      user_agent: "Firefox",
      current: true,
    };
    const there = {
      ...here,
      id: "0192f0c4-0000-7000-8000-0000000000e2",
      ip: "198.51.100.7",
      current: false,
    };
    let sessions = [here, there];
    respondWith("GET", "/api/v1/me/sessions", () => result(200, sessions));
    let ended: string | undefined;
    respondWith("DELETE", "/api/v1/me/sessions/{id}", (_body, request) => {
      ended = request.params?.path?.id;
      sessions = [here];
      return result(204);
    });
    renderApp("/clients");
    await mainNav();
    await user.click(screen.getByRole("button", { name: "Ada Lovelace" }));
    await user.click(await screen.findByRole("menuitem", { name: "Sessions" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Sessions" }));
    const list = await dialog.findByRole("list", { name: "Your sessions" });
    const mine = within(within(list).getByRole("listitem", { name: "192.0.2.10, this session" }));
    expect(mine.queryByRole("button", { name: "Sign Out" })).toBeNull();
    const other = within(within(list).getByRole("listitem", { name: "198.51.100.7" }));
    await user.click(other.getByRole("button", { name: "Sign Out" }));
    await waitFor(() => {
      expect(within(list).queryByRole("listitem", { name: "198.51.100.7" })).toBeNull();
    });
    expect(ended).toBe(there.id);
  });

  it("still signs out locally when the server call fails", async () => {
    const user = userEvent.setup();
    signIn(GRACE);
    respond("POST", "/api/v1/auth/logout", 500);
    const { router } = renderApp("/clients");
    await user.click(await screen.findByRole("button", { name: "Grace Hopper" }));
    await user.click(await screen.findByRole("menuitem", { name: "Sign out" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/login");
    });
  });
});

describe("pages", () => {
  it.each([
    ["/dashboard", "Dashboard"],
    ["/groups", "Groups"],
    ["/alerts", "Alerts"],
    ["/updates", "Updates"],
    ["/update-history", "Update History"],
    ["/exclusions", "Exclusions"],
  ])("%s shows its title and nothing more", async (path, title) => {
    signIn(GRACE);
    renderApp(path);
    expect(await screen.findByRole("heading", { level: 1, name: title })).toBeTruthy();
    expect(screen.queryByText("This section is not built yet.")).toBeNull();
    expect(document.title).toBe(`${title} — Outpost`);
  });

  it("/companies leads to Clients", async () => {
    signIn(GRACE);
    const { router } = renderApp("/companies");
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/clients");
    });
  });

  it("Import Data is a placeholder with its title", async () => {
    signIn(ADA);
    renderApp("/settings/import");
    expect(await screen.findByRole("heading", { level: 1, name: "Import Data" })).toBeTruthy();
    expect(screen.getByText("This section is not built yet.")).toBeTruthy();
    expect(document.title).toBe("Import Data — Outpost");
  });

  it("the not-found page has its title", async () => {
    signIn(GRACE);
    renderApp("/nowhere");
    expect(await screen.findByRole("heading", { name: "Page not found" })).toBeTruthy();
    expect(document.title).toBe("Page not found — Outpost");
  });
});

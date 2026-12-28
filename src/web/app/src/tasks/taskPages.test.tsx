// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetApi, respond, respondWith, result } from "../test/apiMock";
import { ADA, companyPage, renderApp, signIn } from "../test/render";
import { item, log, row, task } from "../test/tasks";
import type { SaveTask, TaskView } from "./queries";

vi.mock("../api/client", () => import("../test/apiMock"));

const CLEAN = task(1, "Clean up", { description: "Old files" });
const CHECK = task(2, "Check disk", {
  systems: ["windows", "macos", "linux"],
  version: 3,
  content: {
    kind: "editor",
    document: {
      format: 1,
      parameters: [
        { name: "limit", label: "Limit", kind: "number", default: null, required: true, secret: false },
      ],
      rows: [
        log("a", "Begin on @device_name@"),
        row("b", {
          kind: "if",
          condition: {
            join: "all",
            tests: [{ variable: "limit", comparison: "less", value: "10" }],
          },
          then: [log("c", "Little")],
          otherwise: [log("d", "Enough")],
        }),
      ],
    },
  },
});

let saved: SaveTask | undefined;

beforeEach(() => {
  resetApi();
  signIn(ADA);
  saved = undefined;
  respond("GET", "/api/v1/rmm/tasks", 200, { items: [item(CLEAN), item(CHECK)] });
  respondWith("GET", "/api/v1/rmm/tasks/{id}", (_body, request) => {
    const found = [CLEAN, CHECK].find((t) =>
      [t.id, String(t.short_id)].includes(request.params?.path?.id ?? ""),
    );
    return found === undefined ? result(404) : result(200, found);
  });
  respond("GET", "/api/v1/companies", 200, companyPage([]));
  respondWith("PUT", "/api/v1/rmm/tasks/{id}", (body) => {
    saved = body as SaveTask;
    return result(200, { ...CHECK, ...saved, version: 4, version_id: "next" });
  });
});

const rowsOf = (t: SaveTask | undefined) =>
  t?.content.kind === "editor" ? t.content.document.rows : [];

describe("Tasks", () => {
  it("lists and searches them, and offers the four kinds in order", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/tasks");
    const table = within(await screen.findByRole("table", { name: "Tasks" }));
    expect(table.getAllByRole("link").map((a) => a.textContent)).toEqual([
      "Check disk",
      "Clean up",
    ]);
    await user.type(screen.getByLabelText("Search tasks"), "old bash");
    expect(table.getAllByRole("link").map((a) => a.textContent)).toEqual(["Clean up"]);

    await user.click(screen.getByRole("button", { name: "Add" }));
    const menu = within(await screen.findByRole("menu"));
    expect(menu.getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "Bash",
      "Batch",
      "PowerShell",
      "Script Editor",
    ]);
    await user.click(menu.getByRole("menuitem", { name: "PowerShell" }));
    expect(await screen.findByRole("heading", { name: "New PowerShell Task" })).toBeTruthy();
    expect(router.state.location.search).toEqual({ kind: "powershell" });
  });

  it("creates a plain one and goes to it", async () => {
    const user = userEvent.setup();
    let sent: SaveTask | undefined;
    respondWith("POST", "/api/v1/rmm/tasks", (body) => {
      sent = body as SaveTask;
      return result(201, CLEAN);
    });
    const { router } = renderApp("/tasks/new?kind=bash");
    await user.type(await screen.findByLabelText("Name"), "Clean up");
    await user.type(screen.getByRole("textbox", { name: "Script" }), "rm x{Enter}echo");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/tasks/${String(CLEAN.short_id)}`);
    });
    expect(sent).toEqual({
      name: "Clean up",
      description: "",
      systems: ["macos", "linux"],
      timeout_seconds: 600,
      content: { kind: "bash", script: "rm x\necho" },
    });
  });

  it("shows no way to change them without the permission", async () => {
    signIn({ ...ADA, role: "technician" });
    renderApp(`/tasks/${String(CLEAN.short_id)}`);
    expect(await screen.findByRole("button", { name: "Run" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    expect(screen.getByRole("textbox", { name: "Script" }).hasAttribute("readonly")).toBe(true);
  });

  it("asks before what was changed is lost", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(`/tasks/${String(CLEAN.short_id)}`);
    await user.type(await screen.findByLabelText("Name"), "!");
    act(() => {
      void router.navigate({ to: "/tasks" });
    });
    const dialog = within(await screen.findByRole("dialog", { name: "Leave Without Saving" }));
    expect(router.state.location.pathname).toBe(`/tasks/${String(CLEAN.short_id)}`);
    await user.click(dialog.getByRole("button", { name: "Leave" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/tasks");
    });
  });
});

describe("The Script Editor", () => {
  const open = async () => {
    renderApp(`/tasks/${String(CHECK.short_id)}`);
    return within(await screen.findByRole("region", { name: "Script Editor" }));
  };

  it("shows what each row does, numbered, with Then and Else", async () => {
    const editor = await open();
    expect(editor.getByText(/^Begin on|^Log: Begin on/).textContent).toBe(
      "Log: Begin on @device_name@",
    );
    expect(editor.getByText("Else")).toBeTruthy();
    expect(
      within(editor.getByRole("list", { name: "Else of row 2" })).getByText("Log: Enough"),
    ).toBeTruthy();
    expect(editor.getByRole("button", { name: "Edit row 4" })).toBeTruthy();
  });

  it("adds a row inside a logic row, from the two groups of the menu", async () => {
    const user = userEvent.setup();
    const editor = await open();
    await user.click(editor.getByRole("button", { name: "Add Row to Then of row 2" }));
    const menu = within(await screen.findByRole("menu"));
    expect(menu.getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "If/Then",
      "If/Then/Else",
      "Loop",
      "Run PowerShell",
      "Run Batch",
      "Run Bash",
      "Set Variable",
      "Log",
      "Wait",
      "End Task",
    ]);
    await user.click(menu.getByRole("menuitem", { name: "Run Bash" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Run Bash" }));
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect((await dialog.findByRole("alert")).textContent).toBe("Enter a script.");
    await user.type(dialog.getByRole("textbox", { name: "Script" }), "df");
    await user.type(dialog.getByLabelText("Save Output To"), "free");
    await user.click(dialog.getByRole("button", { name: "Add" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    // What that row sets is offered to the others.
    await user.click(editor.getByRole("button", { name: "Edit row 2" }));
    const condition = within(await screen.findByRole("dialog", { name: "Edit If/Then/Else" }));
    await user.click(condition.getByRole("combobox", { name: "Variable" }));
    await user.click(await screen.findByRole("option", { name: "free" }));
    await user.click(condition.getByRole("button", { name: "Done" }));

    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved as version 4")).toBeTruthy();
    const logic = rowsOf(saved)[1]?.step;
    if (logic?.kind !== "if") throw new Error("not an if");
    expect(logic.condition.tests).toEqual([{ variable: "free", comparison: "less", value: "10" }]);
    expect(logic.then).toHaveLength(2);
    expect(logic.then[1]?.step).toEqual({
      kind: "run",
      shell: "bash",
      script: "df",
      timeout: null,
      retries: 0,
      save_output_to: "free",
    });
    // The rest is as it was.
    expect(logic.otherwise).toEqual([log("d", "Enough")]);
  });

  it("moves rows by dragging and with the arrow keys, copies, turns off and deletes them", async () => {
    const user = userEvent.setup();
    const editor = await open();
    const line = (text: string) =>
      editor.getByText(text).closest("[class*=line]") as HTMLElement;
    // Row 1 onto the lower half of the line of row 4, which is in Else.
    const dataTransfer = { setData: vi.fn(), setDragImage: vi.fn(), effectAllowed: "" };
    const target = line("Log: Enough");
    vi.spyOn(target, "getBoundingClientRect").mockReturnValue({ top: 0, height: 20 } as DOMRect);
    fireEvent.dragStart(editor.getByRole("button", { name: "Move row 1" }), { dataTransfer });
    const over = new Event("dragover", { bubbles: true, cancelable: true });
    Object.assign(over, { clientY: 15, dataTransfer });
    fireEvent(target, over);
    expect(target.dataset.drop).toBe("after");
    fireEvent.drop(target, { dataTransfer });
    await user.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved as version 4");
    expect(rowsOf(saved)).toHaveLength(1);
    const logic = rowsOf(saved)[0]?.step;
    expect(logic?.kind === "if" && logic.otherwise?.map((r) => r.id)).toEqual(["d", "a"]);

    // Down from the end of Else is out of the logic row.
    fireEvent.keyDown(editor.getByRole("button", { name: "Move row 4" }), { key: "ArrowDown" });
    await user.click(editor.getByRole("button", { name: "Duplicate row 1" }));
    await user.click(editor.getByRole("switch", { name: "Row 1 enabled" }));
    await user.click(editor.getByRole("button", { name: "Delete row 7" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(rowsOf(saved)).toHaveLength(2);
    });
    expect(rowsOf(saved).map((r) => [r.step.kind, r.enabled])).toEqual([
      ["if", false],
      ["if", true],
    ]);
  });

  it("shows what the server refused beside the row and the parameter", async () => {
    const user = userEvent.setup();
    respondWith("PUT", "/api/v1/rmm/tasks/{id}", () =>
      result(422, {
        code: "validation_failed",
        status: 422,
        detail: "The task would not run.",
        problems: [
          { row: "c", detail: "there is no variable 'x'" },
          { parameter: 0, detail: "'limit' is there already" },
        ],
      }),
    );
    const editor = await open();
    await user.click(editor.getByRole("switch", { name: "Row 1 enabled" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("The task would not run.")).toBeTruthy();
    const item = editor.getByText("there is no variable 'x'").closest("li") as HTMLElement;
    expect(within(item).getByText("Log: Little")).toBeTruthy();
    expect(
      within(screen.getByRole("region", { name: "Parameters" })).getByText(
        "'limit' is there already",
      ),
    ).toBeTruthy();
  });

  it("edits parameters: a secret has no default", async () => {
    const user = userEvent.setup();
    await open();
    await user.click(screen.getByRole("button", { name: "Add Parameter" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Parameter" }));
    await user.type(dialog.getByLabelText("Name"), "Limit");
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(await dialog.findByText("There is one with this name.")).toBeTruthy();
    await user.clear(dialog.getByLabelText("Name"));
    await user.type(dialog.getByLabelText("Name"), "token");
    await user.type(dialog.getByLabelText("Default"), "x");
    await user.click(dialog.getByRole("switch", { name: /^Secret/ }));
    expect(dialog.queryByLabelText("Default")).toBeNull();
    await user.click(dialog.getByRole("button", { name: "Add" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved as version 4");
    const parameters =
      saved?.content.kind === "editor" ? saved.content.document.parameters : [];
    expect(parameters[1]).toEqual({
      name: "token",
      label: "",
      kind: "text",
      default: null,
      required: false,
      secret: true,
    });
  });
});

describe("Versions", () => {
  it("are listed, compared with the one before, and restored", async () => {
    const user = userEvent.setup();
    const script = (version: number, text: string): TaskView => ({
      ...CLEAN,
      version,
      content: { kind: "bash", script: text },
    });
    respond("GET", "/api/v1/rmm/tasks/{id}/versions", 200, {
      items: [2, 1].map((version) => ({
        id: `v${String(version)}`,
        version,
        name: "Clean up",
        saved_by: "Ada Lovelace",
        saved_at: "2026-03-01T00:00:00Z",
        restored_from: null,
      })),
    });
    respond("GET", "/api/v1/rmm/tasks/{id}", 200, script(2, "one\nthree"));
    respondWith("GET", "/api/v1/rmm/tasks/{id}/versions/{version}", (_body, request) =>
      result(
        200,
        Number(request.params?.path?.version) === 1 ? script(1, "one\ntwo") : script(2, "one\nthree"),
      ),
    );
    respondWith("POST", "/api/v1/rmm/tasks/{id}/versions/{version}/restore", () => {
      const restored = { ...script(3, "one\ntwo"), version_id: "restored", restored_from: 1 };
      respond("GET", "/api/v1/rmm/tasks/{id}", 200, restored);
      return result(200, restored);
    });
    renderApp(`/tasks/${String(CLEAN.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Versions" }));
    await user.click(await screen.findByRole("button", { name: "View version 2" }));
    const contents = await within(await screen.findByRole("dialog", { name: "Version 2" })).findByLabelText("Contents");
    const changes = [...contents.querySelectorAll<HTMLElement>("[data-kind]")]
      .filter((l) => l.dataset.kind !== "same")
      .map((l) => `${l.dataset.kind ?? ""} ${l.textContent}`);
    expect(changes).toEqual(["removed two", "added three"]);
    await user.keyboard("{Escape}");

    await user.click(screen.getByRole("button", { name: "Restore version 1" }));
    expect(await screen.findByText("Bash, version 3")).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Task" }));
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Script" }).value).toBe(
      "one\ntwo",
    );
  });
});

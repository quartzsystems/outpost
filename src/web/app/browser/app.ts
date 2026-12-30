// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The app in a real browser: Vite serves it, the browser is the Chrome or Edge
// that is installed, and the API's answers are made up here.

import { chromium, type Browser, type Page } from "playwright-core";
import { createServer, type ViteDevServer } from "vite";

/** An answer by "METHOD /path"; a function is given the address. */
export type Answers = Record<string, unknown>;

export interface AppInBrowser {
  /** A page with the app at `path`. */
  open: (path: string, answers: Answers, size?: { width: number; height: number }) => Promise<Page>;
  close: () => Promise<void>;
}

async function launch(): Promise<Browser> {
  const failures: unknown[] = [];
  for (const channel of ["chrome", "msedge"]) {
    try {
      // As people have it: without this the scrollbars are hidden.
      return await chromium.launch({ channel, ignoreDefaultArgs: ["--hide-scrollbars"] });
    } catch (e) {
      failures.push(e);
    }
  }
  throw new AggregateError(failures, "Neither Chrome nor Edge could be started.");
}

export async function startApp(): Promise<AppInBrowser> {
  const server: ViteDevServer = await createServer({
    logLevel: "error",
    server: { host: "127.0.0.1", port: 0, strictPort: false, proxy: {} },
  });
  await server.listen();
  const address = server.resolvedUrls?.local[0];
  if (address === undefined) throw new Error("Vite listens nowhere.");
  const { origin } = new URL(address);
  const browser = await launch();
  return {
    open: async (path, answers, size = { width: 1280, height: 800 }) => {
      const page = await browser.newPage({ viewport: size });
      await page.route(`${origin}/api/**`, async (route) => {
        const request = route.request();
        const key = `${request.method()} ${new URL(request.url()).pathname}`;
        const known = key in answers;
        await route.fulfill({
          status: known ? 200 : 404,
          contentType: known ? "application/json" : "application/problem+json",
          body: JSON.stringify(
            known ? answers[key] : { type: "about:blank", title: `No answer for ${key}`, status: 404 },
          ),
        });
      });
      await page.goto(origin + path);
      return page;
    },
    close: async () => {
      await browser.close();
      await server.close();
    },
  };
}

// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { PackageCrumb } from "../../../../packages/currentPackage";
import { PackagePage } from "../../../../packages/PackagePage";

export const Route = createFileRoute("/_app/policies/packages/$shortId")({
  staticData: { crumb: PackageCrumb },
  component: PackagePage,
});

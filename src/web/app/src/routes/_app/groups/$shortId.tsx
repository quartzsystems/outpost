// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { deviceSearch } from "../../../devices/deviceSearch";
import { GroupCrumb } from "../../../groups/currentGroup";
import { GroupPage } from "../../../groups/GroupPage";

export const Route = createFileRoute("/_app/groups/$shortId")({
  staticData: { crumb: GroupCrumb },
  validateSearch: deviceSearch,
  component: GroupPage,
});

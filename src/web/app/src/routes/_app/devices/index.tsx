// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { usePageTitle } from "../../../components/usePageTitle";
import { DeviceList } from "../../../devices/DeviceList";
import { deviceSearch } from "../../../devices/deviceSearch";

export const Route = createFileRoute("/_app/devices/")({
  validateSearch: deviceSearch,
  component: DevicesPage,
});

function DevicesPage() {
  usePageTitle("Devices");
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  return (
    <DeviceList
      search={search}
      onSearch={(next) => {
        void navigate({ search: next, replace: true });
      }}
    />
  );
}

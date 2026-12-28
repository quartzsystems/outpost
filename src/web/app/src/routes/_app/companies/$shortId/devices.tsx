// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { useCompanyPageTitle, useCurrentCompany } from "../../../../companies/CompanyPage";
import { DeviceList } from "../../../../devices/DeviceList";
import { deviceSearch } from "../../../../devices/deviceSearch";

export const Route = createFileRoute("/_app/companies/$shortId/devices")({
  staticData: { crumb: "Devices" },
  validateSearch: deviceSearch,
  component: CompanyDevicesPage,
});

function CompanyDevicesPage() {
  useCompanyPageTitle("Devices");
  const { group } = Route.useSearch();
  const navigate = Route.useNavigate();
  const company = useCurrentCompany().data;
  return company === undefined ? null : (
    <DeviceList
      companyId={company.id}
      filter={group}
      onFilter={(next) => {
        void navigate({ search: { group: next }, replace: true });
      }}
    />
  );
}

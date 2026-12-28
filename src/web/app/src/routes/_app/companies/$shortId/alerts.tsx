// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { AlertList } from "../../../../alerts/AlertList";
import { useCompanyPageTitle, useCurrentCompany } from "../../../../companies/CompanyPage";
import { useDeviceEvents } from "../../../../devices/useDeviceEvents";

export const Route = createFileRoute("/_app/companies/$shortId/alerts")({
  staticData: { crumb: "Alerts" },
  component: CompanyAlertsPage,
});

function CompanyAlertsPage() {
  useCompanyPageTitle("Alerts");
  useDeviceEvents();
  const company = useCurrentCompany().data;
  return company === undefined ? null : <AlertList companyId={company.id} />;
}

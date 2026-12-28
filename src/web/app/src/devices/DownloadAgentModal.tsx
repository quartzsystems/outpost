// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Alert,
  Anchor,
  Button,
  Center,
  Collapse,
  CopyButton,
  Group,
  Loader,
  Modal,
  NumberInput,
  Paper,
  Select,
  SimpleGrid,
  Stack,
  Tabs,
  Text,
  TextInput,
  Title,
  Tooltip,
  UnstyledButton,
} from "@mantine/core";
import {
  IconAlertCircle,
  IconCheck,
  IconChevronDown,
  IconChevronRight,
  IconCopy,
  IconDownload,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useState } from "react";
import { companiesQueryOptions } from "../admin/companiesQuery";
import type { Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { EnrollmentTokens } from "./EnrollmentTokens";
import { useInstallers } from "./useInstallers";

type Installer = Schemas["Installer"];

const DEFAULT_DAYS = 7;
const MAX_DAYS = 365;
const MAX_USES = 1_000_000;

const SYSTEMS: readonly { system: Installer["system"]; title: string }[] = [
  { system: "windows", title: "Windows" },
  { system: "macos", title: "Mac" },
  { system: "linux", title: "Linux" },
];

interface Props {
  opened: boolean;
  /** The company to start with. */
  companyId?: string | undefined;
  onClose: () => void;
}

/** Installers for one site of a company, and the enrollment tokens they carry. */
export function DownloadAgentModal({ opened, companyId, onClose }: Props) {
  return (
    <Modal opened={opened} onClose={onClose} title="Download Agent" size="xl">
      <Tabs defaultValue="download" keepMounted={false}>
        <Tabs.List mb="md">
          <Tabs.Tab value="download">Download</Tabs.Tab>
          <Tabs.Tab value="tokens">Tokens</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="download" keepMounted>
          <Download companyId={companyId ?? null} />
        </Tabs.Panel>
        <Tabs.Panel value="tokens">
          <EnrollmentTokens />
        </Tabs.Panel>
      </Tabs>
    </Modal>
  );
}

/** A whole number from 1 to `max`. */
function whole(value: number | string, max: number): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= max;
}

function Download({ companyId }: { companyId: string | null }) {
  const [company, setCompany] = useState(companyId);
  const [site, setSite] = useState<string | null>(null);
  const [showOptions, setShowOptions] = useState(false);
  const [days, setDays] = useState<number | string>(DEFAULT_DAYS);
  const [uses, setUses] = useState<number | string>("");
  const optionsId = useId();
  const canSetUrl = useCan("settings.manage");

  const companies = useQuery(companiesQueryOptions);
  const sites = useQuery({ ...sitesQueryOptions(company ?? ""), enabled: company !== null });
  const chosen = companies.data?.find((c) => c.id === company);

  const daysOk = whole(days, MAX_DAYS);
  const usesOk = uses === "" || whole(uses, MAX_USES);
  const installers = useInstallers(
    company !== null && site !== null && daysOk && usesOk
      ? {
          company_id: company,
          site_id: site,
          expires_in_days: days,
          max_uses: typeof uses === "number" ? uses : null,
        }
      : null,
  );
  const failed = companies.error ?? sites.error;
  const Arrow = showOptions ? IconChevronDown : IconChevronRight;

  return (
    <Stack gap="md">
      {failed !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The companies and sites could not be loaded. {failed.message}
        </Alert>
      )}
      <SimpleGrid cols={{ base: 1, xs: 2 }}>
        <Select
          label="Company"
          placeholder="Choose"
          withAsterisk
          searchable
          data={(companies.data ?? []).map((c) => ({ value: c.id, label: c.name }))}
          value={company}
          onChange={(id) => {
            setCompany(id);
            setSite(null);
          }}
        />
        <Select
          label="Site"
          placeholder="Choose"
          withAsterisk
          searchable
          disabled={company === null || sites.data === undefined || sites.data.length === 0}
          data={(sites.data ?? []).map((s) => ({ value: s.id, label: s.name }))}
          value={site}
          onChange={setSite}
        />
      </SimpleGrid>
      {company !== null && sites.data?.length === 0 && (
        <Text size="sm">
          This company has no sites, and every device belongs to one.{" "}
          {chosen !== undefined && (
            <Anchor
              inherit
              renderRoot={(props) => (
                <Link
                  to="/companies/$shortId/sites"
                  params={{ shortId: String(chosen.short_id) }}
                  {...props}
                />
              )}
            >
              Add a site first
            </Anchor>
          )}
        </Text>
      )}

      <div>
        <UnstyledButton
          fz="sm"
          aria-expanded={showOptions}
          aria-controls={optionsId}
          onClick={() => {
            setShowOptions((s) => !s);
          }}
        >
          <Group gap={4}>
            <Arrow aria-hidden size="1rem" stroke={1.75} />
            Options
          </Group>
        </UnstyledButton>
        <Collapse expanded={showOptions} id={optionsId}>
          <SimpleGrid cols={{ base: 1, xs: 2 }} pt="xs">
            <NumberInput
              label="Expires after (days)"
              min={1}
              max={MAX_DAYS}
              allowDecimal={false}
              value={days}
              onChange={setDays}
              error={daysOk ? undefined : `Enter 1 to ${String(MAX_DAYS)} days.`}
            />
            <NumberInput
              label="Uses"
              placeholder="Any number"
              min={1}
              max={MAX_USES}
              allowDecimal={false}
              value={uses}
              onChange={setUses}
              error={usesOk ? undefined : "Enter a number from 1, or nothing."}
            />
          </SimpleGrid>
        </Collapse>
      </div>

      {installers.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {installers.error.message}{" "}
          {canSetUrl &&
            installers.error instanceof ApiProblem &&
            installers.error.code === "site_url_required" && (
              <Anchor inherit renderRoot={(props) => <Link to="/settings/general" {...props} />}>
                Open Settings
              </Anchor>
            )}
        </Alert>
      )}
      {installers.pending && (
        <Center py="md">
          <Loader size="sm" aria-label="Preparing the installers" />
        </Center>
      )}
      {installers.created !== null &&
        SYSTEMS.map(({ system, title }) => {
          const installer = installers.created?.installers.find((i) => i.system === system);
          return (
            installer !== undefined && <System key={system} title={title} installer={installer} />
          );
        })}
    </Stack>
  );
}

function System({ title, installer }: { title: string; installer: Installer }) {
  return (
    <Paper withBorder p="md" component="section" aria-label={title}>
      <Stack gap="sm">
        <Title order={3} size="h4">
          {title}
        </Title>
        <Group gap="sm" align="flex-end" wrap="nowrap">
          <CopyField label="Installer" name={`${title} download link`} value={installer.download_url} />
          <Button
            component="a"
            href={installer.download_url}
            download
            aria-label={`Download for ${title}`}
            leftSection={<IconDownload aria-hidden size="1rem" />}
            style={{ order: -1, flex: "none" }}
          >
            Download
          </Button>
        </Group>
        <CopyField label="Script" name={`${title} install command`} value={installer.command} />
      </Stack>
    </Paper>
  );
}

/** A read-only line of text with a button to copy it. */
function CopyField({ label, name, value }: { label: string; name: string; value: string }) {
  return (
    <TextInput
      label={label}
      aria-label={name}
      readOnly
      value={value}
      style={{ flex: 1 }}
      styles={{ input: { fontFamily: "var(--mantine-font-family-monospace)" } }}
      onFocus={(e) => {
        e.currentTarget.select();
      }}
      rightSection={
        <CopyButton value={value}>
          {({ copied, copy }) => (
            <Tooltip label={copied ? "Copied" : "Copy"}>
              <ActionIcon
                variant="subtle"
                color={copied ? "green" : "gray"}
                aria-label={copied ? `Copied ${name}` : `Copy ${name}`}
                onClick={copy}
              >
                {copied ? (
                  <IconCheck aria-hidden size="1rem" />
                ) : (
                  <IconCopy aria-hidden size="1rem" />
                )}
              </ActionIcon>
            </Tooltip>
          )}
        </CopyButton>
      }
    />
  );
}

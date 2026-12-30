// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Button,
  Group,
  Modal,
  Select,
  SimpleGrid,
  Stack,
  Text,
  TextInput,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle } from "@tabler/icons-react";
import { SitePackageLink } from "../packages/SitePackageLink";
import { countryOptions, regionOptions } from "./places";
import { useSaveSite, type SiteView } from "./sitesQueries";

interface Props {
  company: string;
  /** The site to change, "new" to add one, or null while closed. */
  site: SiteView | "new" | null;
  onClose: () => void;
}

/** Adds a site to a company, or changes one. */
export function SiteModal({ company, site, onClose }: Props) {
  return (
    <Modal
      opened={site !== null}
      onClose={onClose}
      title={site === "new" ? "New Site" : "Edit Site"}
      centered
    >
      {site !== null && (
        <SiteForm company={company} site={site === "new" ? null : site} onDone={onClose} />
      )}
    </Modal>
  );
}

function SiteForm({
  company,
  site,
  onDone,
}: {
  company: string;
  site: SiteView | null;
  onDone: () => void;
}) {
  const save = useSaveSite(company);
  const form = useForm({
    mode: "controlled",
    initialValues: {
      name: site?.name ?? "",
      address_1: site?.address_1 ?? "",
      address_2: site?.address_2 ?? "",
      city: site?.city ?? "",
      country: site?.country ?? null,
      region: site?.region ?? "",
      postal_code: site?.postal_code ?? "",
    },
    validate: {
      name: (v) => (v.trim() === "" ? "Enter a site name." : null),
      address_1: (v) => (v.trim() === "" ? "Enter an address." : null),
    },
  });
  const values = form.getValues();
  const regions = regionOptions(values.country);

  return (
    <form
      noValidate
      onSubmit={form.onSubmit((v) => {
        save.mutate(
          {
            id: site?.id ?? null,
            body: {
              name: v.name.trim(),
              address_1: v.address_1.trim(),
              address_2: v.address_2.trim(),
              city: v.city.trim(),
              region: v.region.trim(),
              postal_code: v.postal_code.trim(),
              country: v.country,
            },
          },
          { onSuccess: onDone },
        );
      })}
    >
      <Stack gap="md">
        {save.error !== null && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {save.error.message}
          </Alert>
        )}
        <TextInput label="Site Name" withAsterisk data-autofocus {...form.getInputProps("name")} />
        <TextInput label="Address" withAsterisk {...form.getInputProps("address_1")} />
        <TextInput label="Address Line 2" {...form.getInputProps("address_2")} />
        <TextInput label="City" {...form.getInputProps("city")} />
        <SimpleGrid cols={{ base: 1, xs: 2 }}>
          <Select
            label="Country"
            placeholder="Choose"
            data={countryOptions()}
            searchable
            clearable
            {...form.getInputProps("country")}
            onChange={(country: string | null) => {
              form.setFieldValue("country", country);
              form.setFieldValue("region", "");
            }}
          />
          {regions === null ? (
            <TextInput label="State/Province" {...form.getInputProps("region")} />
          ) : (
            <Select
              label="State/Province"
              placeholder="Choose"
              data={regions}
              searchable
              clearable
              value={values.region === "" ? null : values.region}
              onChange={(region) => {
                form.setFieldValue("region", region ?? "");
              }}
            />
          )}
        </SimpleGrid>
        <TextInput label="Zip/Postal Code" maw="15rem" {...form.getInputProps("postal_code")} />
        {site !== null && (
          <Text size="sm" component="div">
            Package: <SitePackageLink company={company} site={site.id} />
          </Text>
        )}
        <Group justify="flex-end">
          <Button variant="default" onClick={onDone}>
            Cancel
          </Button>
          <Button type="submit" loading={save.isPending}>
            {site === null ? "Create Site" : "Save"}
          </Button>
        </Group>
      </Stack>
    </form>
  );
}

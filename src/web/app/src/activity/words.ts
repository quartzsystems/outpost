// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/**
 * What an audit action says someone did, to go between their name and the
 * item's: "created the user", "signed in". `noun` is the kind of item
 * named after it, if one is.
 */
export interface ActionWords {
  verb: string;
  noun?: string;
  /** Who did it when no user did, such as an agent. */
  by?: string;
}

/** Actions said in words of their own. */
const WHOLE: Record<string, ActionWords> = {
  "auth.login": { verb: "signed in" },
  "auth.login_failed": { verb: "failed to sign in" },
  "auth.logout": { verb: "signed out" },
  "auth.mfa_challenge": { verb: "was asked for a second factor" },
  "auth.mfa_failed": { verb: "entered a wrong second-factor code" },
  "auth.session_revoked": { verb: "ended a session" },
  "mfa.totp_enroll_started": { verb: "started setting up an authenticator app" },
  "mfa.totp_enabled": { verb: "turned on an authenticator app" },
  "mfa.totp_disabled": { verb: "turned off their authenticator app" },
  "mfa.recovery_codes_regenerated": { verb: "made new recovery codes" },
  "mfa.recovery_code_used": { verb: "signed in with a recovery code" },
  "mfa.reset": { verb: "reset the second factor of", noun: "the user" },
  "user.password_reset": { verb: "reset the sign-in password of", noun: "the user" },
  "user.password_changed": { verb: "changed their sign-in password" },
  "user.avatar_set": { verb: "changed their picture" },
  "user.avatar_remove": { verb: "removed their picture" },
  "settings.update": { verb: "changed the settings" },
  "company.create": { verb: "created the company" },
  "company.update": { verb: "updated the company's details" },
  "company.archive": { verb: "archived the company" },
  "company.favorite": { verb: "added the company to their favorites" },
  "company.unfavorite": { verb: "removed the company from their favorites" },
  "company.logo_set": { verb: "changed the company's logo" },
  "company.logo_remove": { verb: "removed the company's logo" },
  "company.quick_notes_update": { verb: "updated the Quick Notes" },
  "device.enroll": { by: "An agent", verb: "enrolled", noun: "the device" },
  "device.enroll_again": { by: "An agent", verb: "enrolled again", noun: "the device" },
  "device.update_rolled_back": {
    by: "An agent",
    verb: "went back to its version from before an update, on",
    noun: "the device",
  },
  "device.update_refused": { by: "An agent", verb: "refused an update, on", noun: "the device" },
  "enrollment_token.revoke": { verb: "revoked", noun: "an enrollment token" },
  "data.import": { verb: "imported data" },
  "job.create": { verb: "ran", noun: "the task" },
  "job.cancel": { verb: "stopped", noun: "the task" },
  "patching.assess": { verb: "ran an assessment, on", noun: "devices" },
  "patching.install_all": { verb: "had updates installed at once, on", noun: "devices" },
  "patching.install": { verb: "had chosen updates installed, on", noun: "devices" },
  "patching.cancel": { verb: "called off a patching job, on", noun: "the device" },
  "device.restart": { verb: "restarted", noun: "devices" },
  "scheduled_task.pause": { verb: "paused", noun: "the scheduled task" },
  "scheduled_task.resume": { verb: "resumed", noun: "the scheduled task" },
  "terminal.open": { verb: "opened a terminal on", noun: "the device" },
  "terminal.end": { verb: "ended a terminal on", noun: "the device" },
  "device_view.create": { verb: "added", noun: "a view of devices" },
  "device_view.update": { verb: "changed", noun: "a view of devices" },
  "device_view.star": { verb: "starred", noun: "a view of devices" },
  "device_view.unstar": { verb: "took the star from", noun: "a view of devices" },
  "device_view.delete": { verb: "deleted", noun: "a view of devices" },
  "device.uninstall": { verb: "ordered Outpost removed from", noun: "the device" },
  "device.uninstall_cancel": { verb: "took back removing Outpost from", noun: "the device" },
  "device.command_refused": {
    by: "An agent",
    verb: "refused a command, on",
    noun: "the device",
  },
};

const VERBS: Record<string, string> = {
  create: "created",
  update: "updated",
  delete: "deleted",
  archive: "archived",
};

const NOUNS: Record<string, string> = {
  user: "the user",
  role: "the role",
  group: "the group",
  device: "the device",
  site: "the site",
  task: "the task",
  scheduled_task: "the scheduled task",
  enrollment_token: "an enrollment token",
  update_exclusion: "the exclusion",
};

/** The words for an audit action, or the action itself for one not known here. */
export function actionWords(action: string): ActionWords {
  const whole = WHOLE[action];
  if (whole !== undefined) return whole;
  const [resource = "", verb = ""] = action.split(".", 2);
  const v = VERBS[verb];
  const n = NOUNS[resource];
  return v === undefined || n === undefined ? { verb: action } : { verb: v, noun: n };
}

/** What a kind of action is called in a filter: the part before the dot. */
export function categoryLabel(category: string): string {
  const labels: Record<string, string> = {
    auth: "Signing in",
    mfa: "Second factor",
    user: "Users",
    role: "Roles",
    group: "Groups",
    settings: "Settings",
    company: "Companies",
    site: "Sites",
    device: "Devices",
    enrollment_token: "Enrollment tokens",
    task: "Tasks",
    patching: "Patching",
    update_exclusion: "Exclusions",
    job: "Task runs",
    scheduled_task: "Scheduled tasks",
    terminal: "Terminals",
    data: "Data",
  };
  return labels[category] ?? category;
}

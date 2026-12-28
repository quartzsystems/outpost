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
  "organization.create": { verb: "created the organization" },
  "organization.update": { verb: "updated the organization's details" },
  "organization.archive": { verb: "archived the organization" },
  "organization.favorite": { verb: "added the organization to their favorites" },
  "organization.unfavorite": { verb: "removed the organization from their favorites" },
  "organization.logo_set": { verb: "changed the organization's logo" },
  "organization.logo_remove": { verb: "removed the organization's logo" },
  "organization.quick_notes_update": { verb: "updated the Quick Notes" },
  "data.import": { verb: "imported data" },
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
    organization: "Organizations",
    data: "Data",
  };
  return labels[category] ?? category;
}

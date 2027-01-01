// Audit event codes (`<area>.<object>[.<action>]`, defined by the backend in
// crates/axiom-core/src/audit.rs) with the labels the audit page shows.

type AuditTone = 'default' | 'warning' | 'error';

interface AuditArea {
  id: string;
  label: string;
  icon: string;
  events: Record<string, string>;
}

export const AUDIT_AREAS: AuditArea[] = [
  {
    id: 'auth',
    label: 'Sign-in and sessions',
    icon: 'mdi-login-variant',
    events: {
      'auth.sign_in.succeeded': 'Signed in',
      'auth.sign_in.failed': 'Sign-in failed',
      'auth.sign_out': 'Signed out',
      'auth.admin_mode.on': 'Administrator mode on',
      'auth.admin_mode.off': 'Administrator mode off',
    },
  },
  {
    id: 'account',
    label: 'Account security',
    icon: 'mdi-shield-key-outline',
    events: {
      'account.password.changed': 'Password changed',
      'account.password.reset_requested': 'Password reset requested',
      'account.mfa.added': 'Second factor added',
      'account.mfa.updated': 'Second factor changed',
      'account.mfa.removed': 'Second factor removed',
      'account.api_token.created': 'API token created',
      'account.api_token.revoked': 'API token revoked',
      'account.public_key.added': 'Public key added',
      'account.public_key.updated': 'Public key changed',
      'account.public_key.removed': 'Public key removed',
      'account.identity.linked': 'Sign-in identity linked',
      'account.identity.unlinked': 'Sign-in identity unlinked',
    },
  },
  {
    id: 'user',
    label: 'Users',
    icon: 'mdi-account-cog-outline',
    events: {
      'user.created': 'User created',
      'user.updated': 'User updated',
      'user.roles.changed': 'User roles changed',
      'user.deleted': 'User deleted',
    },
  },
  {
    id: 'group',
    label: 'User groups',
    icon: 'mdi-account-group-outline',
    events: {
      'group.created': 'Group created',
      'group.updated': 'Group updated',
      'group.deleted': 'Group deleted',
    },
  },
  {
    id: 'project',
    label: 'Projects',
    icon: 'mdi-folder-outline',
    events: {
      'project.created': 'Project created',
      'project.deleted': 'Project deleted',
      'project.member.added': 'Member added',
      'project.member.removed': 'Member removed',
      'project.archived': 'Project archived',
      'project.restored': 'Project restored from archive',
      'project.imported': 'Projects imported',
      'project.exported': 'Projects exported',
    },
  },
  {
    id: 'share',
    label: 'Shared notes',
    icon: 'mdi-share-variant-outline',
    events: {
      'share.link.created': 'Share link created',
      'share.link.updated': 'Share link changed',
      'share.link.revoked': 'Share link revoked',
      'share.link.locked': 'Share link locked after wrong passwords',
    },
  },
  {
    id: 'design',
    label: 'Designs',
    icon: 'mdi-palette-outline',
    events: {
      'design.created': 'Design created',
      'design.deleted': 'Design deleted',
      'design.imported': 'Designs imported',
      'design.exported': 'Designs exported',
    },
  },
  {
    id: 'template',
    label: 'Finding templates',
    icon: 'mdi-text-box-multiple-outline',
    events: {
      'template.created': 'Template created',
      'template.deleted': 'Template deleted',
      'template.imported': 'Templates imported',
      'template.exported': 'Templates exported',
    },
  },
  {
    id: 'backup',
    label: 'Backups',
    icon: 'mdi-database-arrow-down-outline',
    events: {
      'backup.created': 'Backup created',
      'backup.restored': 'Backup restored',
    },
  },
  {
    id: 'settings',
    label: 'Settings',
    icon: 'mdi-cog-outline',
    events: { 'settings.changed': 'Settings changed' },
  },
  {
    id: 'notice',
    label: 'Notices to users',
    icon: 'mdi-bullhorn-outline',
    events: {
      'notice.created': 'Notice created',
      'notice.updated': 'Notice changed',
      'notice.deleted': 'Notice deleted',
    },
  },
  {
    id: 'plugin',
    label: 'Plugins',
    icon: 'mdi-puzzle-outline',
    events: {
      'plugin.enabled': 'Plugin enabled',
      'plugin.disabled': 'Plugin disabled',
    },
  },
];

const AREA_BY_ID = new Map(AUDIT_AREAS.map((a) => [a.id, a]));

export function auditArea(code: string): AuditArea | undefined {
  return AREA_BY_ID.get(code.split('.')[0]);
}

/** The label of an event code; unknown codes are shown in a readable form of the code itself. */
export function auditLabel(code: string): string {
  const known = auditArea(code)?.events[code];
  if (known) return known;
  const text = code.replace(/[._]+/g, ' ').trim();
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Failures stand out; removals and revocations are highlighted less. */
export function auditTone(code: string): AuditTone {
  if (code.endsWith('.failed') || code === 'share.link.locked') return 'error';
  if (/\.(deleted|removed|revoked|unlinked|restored|disabled)$/.test(code) || code === 'auth.admin_mode.on') return 'warning';
  return 'default';
}

export type UserShort = {
  id: string;
  username: string;
  name: string;
  color: string;
  title_before: string | null;
  first_name: string | null;
  middle_name: string | null;
  last_name: string | null;
  title_after: string | null;
  is_active: boolean;
};

export type User = UserShort & {
  created: string;
  updated: string;
  last_login: string | null;
  email: string | null;
  phone: string | null;
  mobile: string | null;
  must_change_password: boolean;
  scope: string[];
  is_superuser: boolean;
  is_project_admin: boolean;
  is_designer: boolean;
  is_template_editor: boolean;
  is_user_manager: boolean;
  is_guest: boolean;
  is_system_user: boolean;
  is_global_archiver: boolean;
  is_mfa_enabled: boolean;
  has_password: boolean;
  can_login_local: boolean;
  can_login_sso: boolean;
};

export type Member = UserShort & {
  /** Effective roles (own plus group roles). */
  roles: string[];
  /** Added individually; false when a member only through `via_groups`. */
  direct?: boolean;
  direct_roles?: string[];
  via_groups?: string[];
};
export type UserGroup = { id: string; created: string; updated: string; name: string; description: string; members: UserShort[] };
export type ProjectGroup = { id: string; name: string; roles: string[] };
export type FieldworkItem = { id: string; created: string; updated: string; parent: string | null; kind: 'folder' | 'file'; name: string; size: number; created_by: UserShort | null };

export type AuthProvider = { type: 'local' | 'oidc' | 'remoteuser'; id: string; name: string };

export type StatusDefinition = { id: string; label: string; icon?: string; allowed_next_statuses?: string[] | null };

export type ApiSettings = {
  auth_providers: AuthProvider[];
  default_auth_provider: string | null;
  default_reauth_provider: string | null;
  languages: { code: string; name: string; spellcheck: boolean; enabled: boolean }[];
  license: { type: string; error: string | null };
  features: Record<string, boolean>;
  permissions: Record<string, boolean>;
  plugins: { id: string; name: string; frontend_entry: string | null; frontend_settings: Record<string, unknown> }[];
  statuses?: StatusDefinition[];
  project_member_roles?: { role: string; default: boolean }[];
  archiving_threshold?: number;
  ai_agent_disclaimer?: string;
  ai_agent_models?: { id: string; label: string }[];
  /** Only for superusers: the newer version, if there is one. */
  update?: { version: string; running: string; command: string } | null;
};

export type FieldDataType = 'string' | 'markdown' | 'cvss' | 'cwe' | 'date' | 'number' | 'boolean' | 'enum' | 'combobox' | 'user' | 'json' | 'object' | 'list';

export type FieldSpec = {
  id: string;
  type: FieldDataType;
  label?: string;
  help_text?: string | null;
  origin?: 'core' | 'predefined' | 'custom';
  default?: unknown;
  required?: boolean;
  spellcheck?: boolean;
  pattern?: string | null;
  cvss_version?: string | null;
  suggestions?: string[];
  choices?: { value: string; label?: string | null }[];
  schema?: unknown;
  minimum?: number | null;
  maximum?: number | null;
  properties?: FieldSpec[];
  items?: FieldSpec;
};

export type SectionDefinition = { id: string; label: string; fields: FieldSpec[] };

export type LockInfo = { created: string; updated: string; last_ping: string; expires: string; user: UserShort } | null;

export type DesignShort = {
  id: string;
  created: string;
  updated: string;
  source: string;
  scope: 'global' | 'private' | 'project';
  name: string;
  language: string;
  status: string;
  tags: string[];
  usage_count: number;
  details: string;
  assets: string;
};

export type Design = DesignShort & {
  copy_of: string | null;
  lock_info: LockInfo;
  report_template: string;
  report_styles: string;
  report_preview_data: { report: Record<string, unknown>; findings: Record<string, unknown>[] };
  report_sections: SectionDefinition[];
  finding_fields: FieldSpec[];
  finding_ordering: { field: string; order: 'asc' | 'desc' }[];
  finding_grouping: { field: string; order?: string }[] | null;
  default_notes: unknown[];
};

export type Section = {
  id: string;
  created: string;
  updated: string;
  label: string;
  fields: string[];
  project: string;
  project_type: string;
  language: string;
  assignee: UserShort | null;
  status: string;
  data: Record<string, unknown>;
};

export type Finding = {
  id: string;
  created: string;
  updated: string;
  project: string;
  project_type: string;
  language: string;
  template: string | null;
  assignee: UserShort | null;
  status: string;
  order: number;
  data: Record<string, unknown>;
};

export type ProjectShort = {
  id: string;
  created: string;
  updated: string;
  name: string;
  project_type: string;
  language: string;
  tags: string[];
  readonly: boolean;
  source: string;
  copy_of: string | null;
  override_finding_order: boolean;
  members: Member[];
  groups?: ProjectGroup[];
  imported_members: Record<string, unknown>[];
  delete_date: string | null;
};

export type Project = ProjectShort & { sections: Section[]; findings: Finding[] };

export type Translation = {
  id: string;
  created: string;
  updated: string;
  language: string;
  status: string;
  is_main: boolean;
  risk_score: number | null;
  risk_level: string | null;
  data: Record<string, unknown>;
};

export type Template = {
  id: string;
  created: string;
  updated: string;
  usage_count: number;
  source: string;
  tags: string[];
  translations: Translation[];
  lock_info?: LockInfo;
  copy_of?: string | null;
};

export type CheckMessage = {
  level: 'error' | 'warning' | 'info' | 'debug';
  message: string;
  details: string | null;
  location: { type: string; id: string | null; name: string | null; path: string | null } | null;
};

export type MfaMethod = { id: string; method_type: 'totp' | 'fido2' | 'backup'; is_primary: boolean; name: string };

export type ApiToken = { id: string; created: string; name: string; expire_date: string | null; last_used: string | null; admin_permissions_enabled: boolean; token?: string };

export type UploadedFile = { id: string; created: string; updated: string; name: string; resource: string };

export type LoginResponse = { status: 'success' | 'mfa-required' | 'password-change-required'; mfa?: MfaMethod[]; first_login?: boolean };

export type TextRange = { from: number; to: number };

export type CommentAnswer = { id: string; created: string; updated: string; user: UserShort | null; text: string };

export type Comment = {
  id: string;
  created: string;
  updated: string;
  user: UserShort | null;
  status: 'open' | 'resolved';
  text: string;
  /** Absolute field path, e.g. `findings.<id>.data.description`. */
  path: string;
  text_range: TextRange | null;
  text_original: string | null;
  answers: CommentAnswer[];
};

export type SelectionJSON = { ranges: { anchor: number; head: number }[]; main: number };

export type CollabClientInfo = {
  client_id: string;
  client_color: string;
  user: UserShort | null;
  path?: string | null;
  selection?: SelectionJSON | null;
};

export type ReportingData = {
  project: { id: string; project_type: string; override_finding_order: boolean };
  sections: Record<string, Section>;
  findings: Record<string, Finding>;
  comments: Record<string, Comment>;
};

export type Note = {
  id: string;
  created: string;
  updated: string;
  type: 'text' | 'excalidraw';
  title: string;
  text: string;
  checked: boolean | null;
  icon_emoji: string | null;
  order: number;
  parent: string | null;
  assignee?: UserShort | null;
  is_shared?: boolean;
  has_pending_share_files?: boolean;
};

export type ShareInfo = {
  id: string;
  created: string;
  updated: string;
  shared_by: UserShort | null;
  expire_date: string;
  is_revoked: boolean;
  is_active: boolean;
  password: string | null;
  permissions_write: boolean;
  comment: string | null;
  pending_file_ids: string[];
  pending_files: { id: string; name: string; resource: string }[];
};

export type ShareInfoPublic = {
  id: string;
  expire_date: string;
  permissions_write: boolean;
  password_required: boolean;
  password_verified: boolean;
  note_id: string;
};

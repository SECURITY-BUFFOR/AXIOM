//! Accounts, roles and user administration.
//!
//! Roles are flags on the account. Superuser powers count only while admin mode is on for the
//! session (or the API token carries them): see [`User::is_admin`]. User managers administer
//! accounts except superusers. Guests are limited by the `GUEST_USERS_CAN_*` settings.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use axiom_db::users::{Profile, UserRow};

use crate::audit::{self, Event, Subject};
use crate::pagination::{Page, PageRequest};
use crate::{ApiError, AppContext};

/// An account as the services see it.
#[derive(Clone)]
pub struct User {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub username: String,
    pub email: Option<String>,
    pub title_before: Option<String>,
    pub first_name: Option<String>,
    pub middle_name: Option<String>,
    pub last_name: Option<String>,
    pub title_after: Option<String>,
    pub phone: Option<String>,
    pub mobile: Option<String>,
    pub color: String,
    pub is_active: bool,
    pub is_superuser: bool,
    pub is_project_admin: bool,
    pub is_user_manager: bool,
    pub is_designer: bool,
    pub is_template_editor: bool,
    pub is_guest: bool,
    pub is_system_user: bool,
    pub is_global_archiver: bool,
    pub must_change_password: bool,
    /// Password sign-in allowed for this account.
    pub can_login_local: bool,
    pub last_login: Option<DateTime<Utc>>,
    pub mfa_failures: i32,
    pub is_mfa_enabled: bool,
    /// At least one SSO identity is linked.
    pub has_identity: bool,
    /// Stored hash in hasher notation (never serialised).
    pub(crate) password_hash: Option<String>,
}

impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("User")
            .field("id", &self.id)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl From<UserRow> for User {
    fn from(r: UserRow) -> Self {
        User {
            id: r.id,
            created: r.created,
            updated: r.updated,
            username: r.username,
            email: r.email,
            title_before: r.title_before,
            first_name: r.first_name,
            middle_name: r.middle_name,
            last_name: r.last_name,
            title_after: r.title_after,
            phone: r.phone,
            mobile: r.mobile,
            color: r.color,
            is_active: r.is_active,
            is_superuser: r.is_superuser,
            is_project_admin: r.is_project_admin,
            is_user_manager: r.is_user_manager,
            is_designer: r.is_designer,
            is_template_editor: r.is_template_editor,
            is_guest: r.is_guest,
            is_system_user: r.is_system_user,
            is_global_archiver: r.is_global_archiver,
            must_change_password: r.must_change_password,
            can_login_local: r.local_login_allowed,
            last_login: r.last_login,
            mfa_failures: r.mfa_failures,
            is_mfa_enabled: r.has_mfa,
            has_identity: r.has_identity,
            password_hash: r.password_hash,
        }
    }
}

/// Things guests may or may not do, each switched by a `GUEST_USERS_CAN_*` setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestRule {
    EditProjects,
    UpdateProjectSettings,
    CreateProjects,
    DeleteProjects,
    ImportProjects,
    SeeAllUsers,
    ShareNotes,
}

impl GuestRule {
    pub fn setting(self) -> &'static str {
        match self {
            GuestRule::EditProjects => "GUEST_USERS_CAN_EDIT_PROJECTS",
            GuestRule::UpdateProjectSettings => "GUEST_USERS_CAN_UPDATE_PROJECT_SETTINGS",
            GuestRule::CreateProjects => "GUEST_USERS_CAN_CREATE_PROJECTS",
            GuestRule::DeleteProjects => "GUEST_USERS_CAN_DELETE_PROJECTS",
            GuestRule::ImportProjects => "GUEST_USERS_CAN_IMPORT_PROJECTS",
            GuestRule::SeeAllUsers => "GUEST_USERS_CAN_SEE_ALL_USERS",
            GuestRule::ShareNotes => "GUEST_USERS_CAN_SHARE_NOTES",
        }
    }
}

impl User {
    /// Display name from the name parts, or the username when there are none.
    pub fn name(&self) -> String {
        let parts: Vec<&str> = [
            &self.title_before,
            &self.first_name,
            &self.middle_name,
            &self.last_name,
            &self.title_after,
        ]
        .into_iter()
        .filter_map(|p| p.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .collect();
        if parts.is_empty() {
            self.username.clone()
        } else {
            parts.join(" ")
        }
    }

    pub fn has_password(&self) -> bool {
        self.password_hash.is_some()
    }

    /// Superuser powers in effect (admin mode on, or an admin API token).
    pub fn is_admin(&self, admin_enabled: bool) -> bool {
        self.is_superuser && admin_enabled
    }

    /// May create and edit accounts (superusers only for other superusers).
    pub fn can_manage_users(&self, admin_enabled: bool) -> bool {
        self.is_admin(admin_enabled) || self.is_user_manager
    }

    /// May administer `target` (edit, reset password, remove credentials).
    pub fn can_manage(&self, target: &User, admin_enabled: bool) -> bool {
        self.is_admin(admin_enabled) || (self.is_user_manager && !target.is_superuser)
    }

    /// Guest restriction check: non-guests and project admins are never restricted.
    pub fn guest_allows(&self, ctx: &AppContext, rule: GuestRule) -> bool {
        !self.is_guest || self.is_project_admin || ctx.config.get_bool(rule.setting())
    }

    /// Effective roles for the web interface. In admin mode a superuser has every role.
    pub fn scope(&self, admin_enabled: bool) -> Vec<&'static str> {
        if self.is_admin(admin_enabled) {
            return vec![
                "admin",
                "project_admin",
                "user_manager",
                "designer",
                "template_editor",
                "global_archiver",
            ];
        }
        let mut s = Vec::new();
        for (on, name) in [
            (self.is_project_admin, "project_admin"),
            (self.is_user_manager, "user_manager"),
            (self.is_designer, "designer"),
            (self.is_template_editor, "template_editor"),
            (self.is_global_archiver, "global_archiver"),
            (self.is_guest, "guest"),
            (self.is_system_user, "system"),
        ] {
            if on {
                s.push(name);
            }
        }
        s
    }

    /// The public part of an account (member lists, authors, assignees).
    pub fn short_json(&self) -> Value {
        json!({
            "id": self.id,
            "username": self.username,
            "name": self.name(),
            "color": self.color,
            "title_before": self.title_before,
            "first_name": self.first_name,
            "middle_name": self.middle_name,
            "last_name": self.last_name,
            "title_after": self.title_after,
            "is_active": self.is_active,
        })
    }

    /// The full account; `admin_enabled` only affects `scope`.
    pub fn json(&self, admin_enabled: bool) -> Value {
        let mut v = self.short_json();
        let extra = json!({
            "created": self.created,
            "updated": self.updated,
            "last_login": self.last_login,
            "email": self.email,
            "phone": self.phone,
            "mobile": self.mobile,
            "must_change_password": self.must_change_password,
            "scope": self.scope(admin_enabled),
            "is_superuser": self.is_superuser,
            "is_project_admin": self.is_project_admin,
            "is_designer": self.is_designer,
            "is_template_editor": self.is_template_editor,
            "is_user_manager": self.is_user_manager,
            "is_guest": self.is_guest,
            "is_system_user": self.is_system_user,
            "is_global_archiver": self.is_global_archiver,
            "is_mfa_enabled": self.is_mfa_enabled,
            "has_password": self.has_password(),
            "can_login_local": self.can_login_local,
            "can_login_sso": self.has_identity,
        });
        if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
            m.extend(e);
        }
        v
    }

    /// Values a new password must not resemble.
    pub fn password_context(&self) -> Vec<&str> {
        let mut v = vec![self.username.as_str()];
        for p in [&self.email, &self.first_name, &self.last_name] {
            if let Some(s) = p.as_deref() {
                v.push(s);
            }
        }
        if let Some(local) = self.email.as_deref().and_then(|e| e.split('@').next()) {
            v.push(local);
        }
        v
    }
}

/// Input for creating an account (CLI, tests and the admin API).
#[derive(Clone, Debug, Default)]
pub struct CreateUserInput {
    pub username: String,
    /// `None`: the account has no password (SSO only, or set later).
    pub password: Option<String>,
    pub email: Option<String>,
    pub title_before: Option<String>,
    pub first_name: Option<String>,
    pub middle_name: Option<String>,
    pub last_name: Option<String>,
    pub title_after: Option<String>,
    pub phone: Option<String>,
    pub mobile: Option<String>,
    pub color: Option<String>,
    pub must_change_password: bool,
    pub is_active: bool,
    pub is_superuser: bool,
    pub is_project_admin: bool,
    pub is_user_manager: bool,
    pub is_designer: bool,
    pub is_template_editor: bool,
    pub is_guest: bool,
    pub is_system_user: bool,
    pub is_global_archiver: bool,
    pub can_login_local: bool,
}

/// Changes to an account; `None` leaves a value as it is. For text fields
/// `Some(None)` clears the value.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct UserPatch {
    pub username: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub email: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub title_before: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub first_name: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub middle_name: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub last_name: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub title_after: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub phone: Option<Option<String>>,
    #[serde(deserialize_with = "nullable")]
    pub mobile: Option<Option<String>>,
    pub color: Option<String>,
    pub is_active: Option<bool>,
    pub is_superuser: Option<bool>,
    pub is_project_admin: Option<bool>,
    pub is_user_manager: Option<bool>,
    pub is_designer: Option<bool>,
    pub is_template_editor: Option<bool>,
    pub is_guest: Option<bool>,
    pub is_system_user: Option<bool>,
    pub is_global_archiver: Option<bool>,
    pub must_change_password: Option<bool>,
    pub can_login_local: Option<bool>,
}

/// Present-but-null becomes `Some(None)`; absent stays `None` (with `#[serde(default)]`).
fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

impl UserPatch {
    /// True when the patch touches a role or the active flag (administration only).
    pub fn touches_roles(&self) -> bool {
        self.is_active.is_some()
            || self.is_superuser.is_some()
            || self.is_project_admin.is_some()
            || self.is_user_manager.is_some()
            || self.is_designer.is_some()
            || self.is_template_editor.is_some()
            || self.is_guest.is_some()
            || self.is_system_user.is_some()
            || self.is_global_archiver.is_some()
            || self.must_change_password.is_some()
            || self.can_login_local.is_some()
    }

    /// Whether the patch changes how `user` signs in or gets back into the account: the
    /// username, or the address that receives password-reset links.
    pub fn changes_sign_in(&self, user: &User) -> bool {
        self.username
            .as_deref()
            .is_some_and(|u| u.trim() != user.username)
            || self
                .email
                .clone()
                .is_some_and(|e| clean_opt(e) != user.email)
    }

    /// Only the personal fields (what users may change on themselves).
    pub fn personal_only(self) -> Self {
        UserPatch {
            username: self.username,
            email: self.email,
            title_before: self.title_before,
            first_name: self.first_name,
            middle_name: self.middle_name,
            last_name: self.last_name,
            title_after: self.title_after,
            phone: self.phone,
            mobile: self.mobile,
            color: self.color,
            ..Default::default()
        }
    }
}

/// A short palette for user colours (avatars, collaboration cursors).
const COLORS: &[&str] = &[
    "#64b5f6", "#4db6ac", "#81c784", "#ffb74d", "#e57373", "#ba68c8", "#7986cb", "#4dd0e1",
    "#aed581", "#ff8a65", "#f06292", "#9575cd",
];

fn pick_color(id: Uuid) -> String {
    COLORS[(id.as_bytes()[0] as usize) % COLORS.len()].to_string()
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub(crate) const MAX_USERNAME: usize = 150;

pub(crate) fn check_username(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::field("username", "This field may not be blank."));
    }
    if name.chars().count() > MAX_USERNAME {
        return Err(ApiError::field(
            "username",
            "Usernames can have at most 150 characters.",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '@' | '+' | '-' | '_'))
    {
        return Err(ApiError::field(
            "username",
            "Use only letters, digits and the characters . @ + - _",
        ));
    }
    Ok(name.to_string())
}

fn check_color(c: &str) -> Result<String, ApiError> {
    let ok = c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    if ok {
        Ok(c.to_ascii_lowercase())
    } else {
        Err(ApiError::field("color", "Use a colour like #64b5f6."))
    }
}

fn check_email(e: Option<String>) -> Result<Option<String>, ApiError> {
    let e = clean_opt(e);
    if let Some(addr) = &e {
        let valid = addr.len() <= 254
            && addr
                .split_once('@')
                .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.'))
            && !addr.chars().any(char::is_whitespace);
        if !valid {
            return Err(ApiError::field("email", "Enter a valid email address."));
        }
    }
    Ok(e)
}

/// Filter for [`UserService::list`].
#[derive(Clone, Debug, Default)]
pub struct ListQuery {
    pub search: Option<String>,
    /// Only for those who may see the email addresses.
    pub search_email: bool,
    pub ordering: Option<String>,
    pub is_active: Option<bool>,
}

/// A new password for an account.
#[derive(Clone, Copy, Debug)]
pub struct PasswordChange<'a> {
    pub password: &'a str,
    /// Another one must be chosen at the next sign-in.
    pub must_change: bool,
    /// Gives new tries for the second factor to an account that is locked.
    pub unlock: bool,
    /// Lookup digest of the session that made the change. It goes on.
    pub keep_session: Option<&'a [u8]>,
    pub actor: Option<&'a User>,
}

impl<'a> PasswordChange<'a> {
    pub fn to(password: &'a str) -> Self {
        Self {
            password,
            must_change: false,
            unlock: false,
            keep_session: None,
            actor: None,
        }
    }
}

pub struct UserService;

impl UserService {
    pub async fn get(ctx: &AppContext, id: Uuid) -> Result<Option<User>, ApiError> {
        Ok(axiom_db::users::get(&ctx.db.pool, id)
            .await?
            .map(User::from))
    }

    pub async fn get_many(ctx: &AppContext, ids: &[Uuid]) -> Result<Vec<User>, ApiError> {
        Ok(axiom_db::users::get_many(&ctx.db.pool, ids)
            .await?
            .into_iter()
            .map(User::from)
            .collect())
    }

    /// Case-insensitive lookup by username.
    pub async fn by_username(ctx: &AppContext, username: &str) -> Result<Option<User>, ApiError> {
        Ok(axiom_db::users::by_username(&ctx.db.pool, username.trim())
            .await?
            .map(User::from))
    }

    /// Create an account. Validates the username, email and (when given) the password.
    pub async fn create(ctx: &AppContext, input: CreateUserInput) -> Result<User, ApiError> {
        let username = check_username(&input.username)?;
        let email = check_email(input.email)?;
        if axiom_db::users::username_taken(&ctx.db.pool, &username, None).await? {
            return Err(ApiError::field(
                "username",
                "A user with that username already exists.",
            ));
        }
        let id = Uuid::new_v4();
        let profile = Profile {
            username,
            email,
            title_before: clean_opt(input.title_before),
            first_name: clean_opt(input.first_name),
            middle_name: clean_opt(input.middle_name),
            last_name: clean_opt(input.last_name),
            title_after: clean_opt(input.title_after),
            phone: clean_opt(input.phone),
            mobile: clean_opt(input.mobile),
            color: match input.color {
                Some(c) => check_color(&c)?,
                None => pick_color(id),
            },
            is_active: input.is_active,
            is_superuser: input.is_superuser,
            is_project_admin: input.is_project_admin,
            is_user_manager: input.is_user_manager,
            is_designer: input.is_designer,
            is_template_editor: input.is_template_editor,
            is_guest: input.is_guest,
            is_system_user: input.is_system_user,
            is_global_archiver: input.is_global_archiver,
            must_change_password: input.must_change_password,
            local_login_allowed: input.can_login_local,
        };
        let hash = match input.password.as_deref().filter(|p| !p.is_empty()) {
            Some(pw) => {
                let mut related = vec![profile.username.as_str()];
                if let Some(e) = profile.email.as_deref() {
                    related.push(e);
                }
                crate::password::validate(pw, &related, "password")?;
                Some(crate::password::hash_async(pw.to_string()).await?)
            }
            None => None,
        };
        let row = axiom_db::users::insert(&ctx.db.pool, id, &profile, hash.as_deref())
            .await
            .map_err(|e| {
                if e.is_unique_violation() {
                    ApiError::field("username", "A user with that username already exists.")
                } else {
                    e.into()
                }
            })?;
        Ok(User::from(row))
    }

    /// Apply a patch. Permission checks are the caller's job; this validates values.
    pub async fn update(ctx: &AppContext, user: &User, patch: UserPatch) -> Result<User, ApiError> {
        let username = patch.username.as_deref().map(check_username).transpose()?;
        if let Some(u) = &username
            && !u.eq_ignore_ascii_case(&user.username)
            && axiom_db::users::username_taken(&ctx.db.pool, u, Some(user.id)).await?
        {
            return Err(ApiError::field(
                "username",
                "A user with that username already exists.",
            ));
        }
        let email = patch.email.map(check_email).transpose()?;
        let color = patch.color.as_deref().map(check_color).transpose()?;
        // `user` may be out of date by now, so only what the patch names is written.
        let apply = |p: &mut Profile| {
            fn set<T>(field: &mut T, value: Option<T>) {
                if let Some(value) = value {
                    *field = value;
                }
            }
            set(&mut p.username, username);
            set(&mut p.email, email);
            set(&mut p.color, color);
            set(&mut p.title_before, patch.title_before.map(clean_opt));
            set(&mut p.first_name, patch.first_name.map(clean_opt));
            set(&mut p.middle_name, patch.middle_name.map(clean_opt));
            set(&mut p.last_name, patch.last_name.map(clean_opt));
            set(&mut p.title_after, patch.title_after.map(clean_opt));
            set(&mut p.phone, patch.phone.map(clean_opt));
            set(&mut p.mobile, patch.mobile.map(clean_opt));
            set(&mut p.is_active, patch.is_active);
            set(&mut p.is_superuser, patch.is_superuser);
            set(&mut p.is_project_admin, patch.is_project_admin);
            set(&mut p.is_user_manager, patch.is_user_manager);
            set(&mut p.is_designer, patch.is_designer);
            set(&mut p.is_template_editor, patch.is_template_editor);
            set(&mut p.is_guest, patch.is_guest);
            set(&mut p.is_system_user, patch.is_system_user);
            set(&mut p.is_global_archiver, patch.is_global_archiver);
            set(&mut p.must_change_password, patch.must_change_password);
            set(&mut p.local_login_allowed, patch.can_login_local);
        };
        let ways = crate::sso::ways(ctx);
        let row = axiom_db::users::change(&ctx.db.pool, user.id, &ways, apply)
            .await
            .map_err(|e| {
                if e.is_unique_violation() {
                    ApiError::field("username", "A user with that username already exists.")
                } else {
                    e.into()
                }
            })?
            .ok_or_else(ApiError::not_found)?;
        Ok(User::from(row))
    }

    /// Set a new password after checking the password rules. Ends every other session of the user.
    pub async fn set_password(
        ctx: &AppContext,
        user: &User,
        new: PasswordChange<'_>,
    ) -> Result<(), ApiError> {
        crate::password::validate(new.password, &user.password_context(), "password")?;
        let hash = crate::password::hash_async(new.password.to_string()).await?;
        let stored = axiom_db::users::NewPassword {
            hash: &hash,
            must_change: new.must_change,
            unlock: new.unlock,
            keep_session: new.keep_session,
        };
        axiom_db::users::set_password(&ctx.db.pool, user.id, stored).await?;
        audit::record(
            ctx,
            Event::PasswordChanged,
            new.actor,
            Some(Subject::user(user)),
            json!({}),
        )
        .await;
        Ok(())
    }

    /// Users visible to `viewer`, paginated. Guests without `GUEST_USERS_CAN_SEE_ALL_USERS`
    /// see only themselves and the people they share projects with.
    pub async fn list(
        ctx: &AppContext,
        viewer: &User,
        query: &ListQuery,
        page: PageRequest,
    ) -> Result<Page<User>, ApiError> {
        let only = if viewer.guest_allows(ctx, GuestRule::SeeAllUsers) {
            None
        } else {
            Some(axiom_db::users::project_peer_ids(&ctx.db.pool, viewer.id).await?)
        };
        let order = match query.ordering.as_deref() {
            Some(o) => axiom_db::users::Order::parse(o)
                .ok_or_else(|| ApiError::field("ordering", "Unknown ordering."))?,
            None => Default::default(),
        };
        let filter = axiom_db::users::Filter {
            search: query.search.clone(),
            search_email: query.search_email,
            only,
            is_active: query.is_active,
            order,
        };
        let rows = axiom_db::users::list(&ctx.db.pool, &filter, page.offset, page.limit).await?;
        Ok(page.finish(rows).map(User::from))
    }

    /// May `viewer` see `target` at all?
    pub async fn can_see(ctx: &AppContext, viewer: &User, target: &User) -> Result<bool, ApiError> {
        if viewer.id == target.id || viewer.guest_allows(ctx, GuestRule::SeeAllUsers) {
            return Ok(true);
        }
        Ok(axiom_db::users::project_peer_ids(&ctx.db.pool, viewer.id)
            .await?
            .contains(&target.id))
    }

    /// Delete an account. Refused for the acting user itself, for the last superuser who can sign
    /// in and for holders of archive key parts.
    pub async fn delete(ctx: &AppContext, target: &User, actor: &User) -> Result<(), ApiError> {
        if target.id == actor.id {
            return Err(ApiError::bad_request("You cannot delete your own account."));
        }
        if axiom_db::users::holds_archive_key_parts(&ctx.db.pool, target.id).await? {
            return Err(ApiError::bad_request(
                "This user holds key parts of archived projects and cannot be deleted. Restore or delete those archives first.",
            ));
        }
        match axiom_db::users::delete(&ctx.db.pool, target.id, &crate::sso::ways(ctx)).await {
            Ok(true) => {}
            Ok(false) => return Err(ApiError::not_found()),
            Err(e) if e.is_foreign_key_violation() => {
                return Err(ApiError::bad_request(
                    "This user is still referenced and cannot be deleted.",
                ));
            }
            Err(e) => return Err(e.into()),
        }
        // What belongs to the personal notes.
        let notes = crate::files::Owner::user_notes(target.id);
        crate::files::delete_owner(ctx, notes).await?;
        crate::collab::forget_stream(ctx, target.id).await?;
        audit::record(
            ctx,
            Event::UserDeleted,
            Some(actor),
            Some(Subject::user(target)),
            json!({}),
        )
        .await;
        Ok(())
    }
}

/// Parse the JSON body of an account creation request (admin API).
pub fn create_input_from_json(body: &Map<String, Value>) -> Result<CreateUserInput, ApiError> {
    let text = |k: &str| -> Result<Option<String>, ApiError> {
        match body.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(ApiError::field(k, "Not a valid string.")),
        }
    };
    let flag = |k: &str, default: bool| -> Result<bool, ApiError> {
        match body.get(k) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(ApiError::field(k, "Must be a valid boolean.")),
        }
    };
    let username = text("username")?.unwrap_or_default();
    if username.trim().is_empty() {
        return Err(ApiError::field("username", "This field is required."));
    }
    Ok(CreateUserInput {
        username,
        password: text("password")?,
        email: text("email")?,
        title_before: text("title_before")?,
        first_name: text("first_name")?,
        middle_name: text("middle_name")?,
        last_name: text("last_name")?,
        title_after: text("title_after")?,
        phone: text("phone")?,
        mobile: text("mobile")?,
        color: text("color")?,
        must_change_password: flag("must_change_password", false)?,
        is_active: flag("is_active", true)?,
        is_superuser: flag("is_superuser", false)?,
        is_project_admin: flag("is_project_admin", false)?,
        is_user_manager: flag("is_user_manager", false)?,
        is_designer: flag("is_designer", false)?,
        is_template_editor: flag("is_template_editor", false)?,
        is_guest: flag("is_guest", false)?,
        is_system_user: flag("is_system_user", false)?,
        is_global_archiver: flag("is_global_archiver", false)?,
        can_login_local: flag("can_login_local", true)?,
    })
}

// ---- administration (user managers and superusers) ----

fn superuser_flag_denied() -> ApiError {
    ApiError::permission_denied(
        "Only superusers with admin mode on can grant or remove superuser permissions.",
    )
}

impl UserService {
    /// Create an account through the admin API.
    pub async fn admin_create(
        ctx: &AppContext,
        actor: &User,
        admin_enabled: bool,
        body: &Map<String, Value>,
    ) -> Result<User, ApiError> {
        if !actor.can_manage_users(admin_enabled) {
            return Err(ApiError::denied());
        }
        let input = create_input_from_json(body)?;
        if input.is_superuser && !actor.is_admin(admin_enabled) {
            return Err(superuser_flag_denied());
        }
        let user = Self::create(ctx, input).await?;
        audit::record(
            ctx,
            Event::UserCreated,
            Some(actor),
            Some(Subject::user(&user)),
            json!({"scope": user.scope(false)}),
        )
        .await;
        Ok(user)
    }

    /// Change an account through the admin API.
    pub async fn admin_update(
        ctx: &AppContext,
        actor: &User,
        admin_enabled: bool,
        target: &User,
        patch: UserPatch,
    ) -> Result<User, ApiError> {
        if !actor.can_manage(target, admin_enabled) {
            return Err(ApiError::denied());
        }
        if patch.is_superuser.is_some_and(|v| v != target.is_superuser)
            && !actor.is_admin(admin_enabled)
        {
            return Err(superuser_flag_denied());
        }
        if target.id == actor.id && patch.is_active == Some(false) {
            return Err(ApiError::field(
                "is_active",
                "You cannot deactivate your own account.",
            ));
        }
        let roles_changed = patch.touches_roles();
        let updated = Self::update(ctx, target, patch).await?;
        if target.is_active && !updated.is_active {
            axiom_db::sessions::remove_for_user(&ctx.db.pool, target.id, None).await?;
        }
        let event = if roles_changed
            && (updated.scope(false) != target.scope(false)
                || updated.is_superuser != target.is_superuser
                || updated.is_active != target.is_active)
        {
            Event::UserRolesChanged
        } else {
            Event::UserUpdated
        };
        audit::record(
            ctx,
            event,
            Some(actor),
            Some(Subject::user(&updated)),
            json!({"scope": updated.scope(false), "is_superuser": updated.is_superuser, "is_active": updated.is_active}),
        )
        .await;
        Ok(updated)
    }

    /// Change one's own personal data (roles and flags in the request are ignored).
    pub async fn update_self(
        ctx: &AppContext,
        user: &User,
        patch: UserPatch,
    ) -> Result<User, ApiError> {
        let updated = Self::update(ctx, user, patch.personal_only()).await?;
        audit::record(
            ctx,
            Event::UserUpdated,
            Some(user),
            Some(Subject::user(&updated)),
            json!({}),
        )
        .await;
        Ok(updated)
    }

    /// Set another user's password (admin API). The user must change it at the next sign-in
    /// unless `must_change` is false.
    pub async fn admin_set_password(
        ctx: &AppContext,
        actor: &User,
        admin_enabled: bool,
        target: &User,
        password: &str,
        must_change: bool,
    ) -> Result<User, ApiError> {
        if !actor.can_manage(target, admin_enabled) {
            return Err(ApiError::denied());
        }
        let new = PasswordChange {
            must_change,
            unlock: true,
            actor: Some(actor),
            ..PasswordChange::to(password)
        };
        Self::set_password(ctx, target, new).await?;
        Self::get(ctx, target.id)
            .await?
            .ok_or_else(ApiError::not_found)
    }

    /// Delete an account through the admin API.
    pub async fn admin_delete(
        ctx: &AppContext,
        actor: &User,
        admin_enabled: bool,
        target: &User,
    ) -> Result<(), ApiError> {
        if !actor.can_manage(target, admin_enabled) {
            return Err(ApiError::denied());
        }
        Self::delete(ctx, target, actor).await
    }
}

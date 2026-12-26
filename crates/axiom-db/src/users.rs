//! `users`: accounts, roles and sign-in bookkeeping.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::DbResult;

/// One account, plus two facts derived from other tables (`has_mfa`, `has_identity`).
#[derive(Clone, Debug, FromRow)]
pub struct UserRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub username: String,
    pub password_hash: Option<String>,
    pub password_changed: Option<DateTime<Utc>>,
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
    pub local_login_allowed: bool,
    pub last_login: Option<DateTime<Utc>>,
    pub mfa_failures: i32,
    pub has_mfa: bool,
    pub has_identity: bool,
}

const SELECT: &str = "SELECT u.*, \
     EXISTS (SELECT 1 FROM mfa_methods m WHERE m.user_id = u.id) AS has_mfa, \
     EXISTS (SELECT 1 FROM auth_identities i WHERE i.user_id = u.id) AS has_identity \
     FROM users u";

/// Columns a service may change with [`save`] (everything except ids, timestamps, the
/// password and sign-in counters, which have their own functions).
#[derive(Clone, Debug, Default)]
pub struct Profile {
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
    pub local_login_allowed: bool,
}

impl From<&UserRow> for Profile {
    fn from(r: &UserRow) -> Self {
        Profile {
            username: r.username.clone(),
            email: r.email.clone(),
            title_before: r.title_before.clone(),
            first_name: r.first_name.clone(),
            middle_name: r.middle_name.clone(),
            last_name: r.last_name.clone(),
            title_after: r.title_after.clone(),
            phone: r.phone.clone(),
            mobile: r.mobile.clone(),
            color: r.color.clone(),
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
            local_login_allowed: r.local_login_allowed,
        }
    }
}

pub async fn get(pool: &PgPool, id: Uuid) -> DbResult<Option<UserRow>> {
    Ok(sqlx::query_as(&format!("{SELECT} WHERE u.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn get_many(pool: &PgPool, ids: &[Uuid]) -> DbResult<Vec<UserRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(&format!("{SELECT} WHERE u.id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await?)
}

/// Case-insensitive lookup.
pub async fn by_username(pool: &PgPool, username: &str) -> DbResult<Option<UserRow>> {
    Ok(
        sqlx::query_as(&format!("{SELECT} WHERE lower(u.username) = lower($1)"))
            .bind(username)
            .fetch_optional(pool)
            .await?,
    )
}

/// Active accounts with this email address (case-insensitive).
pub async fn active_by_email(pool: &PgPool, email: &str) -> DbResult<Vec<UserRow>> {
    Ok(sqlx::query_as(&format!(
        "{SELECT} WHERE lower(u.email) = lower($1) AND u.is_active"
    ))
    .bind(email)
    .fetch_all(pool)
    .await?)
}

pub async fn username_taken(pool: &PgPool, username: &str, except: Option<Uuid>) -> DbResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE lower(username) = lower($1) AND id IS DISTINCT FROM $2)",
    )
    .bind(username)
    .bind(except)
    .fetch_one(pool)
    .await?)
}

/// Create an account. `password_hash` is already in hasher notation (or `None`).
pub async fn insert(
    pool: &PgPool,
    id: Uuid,
    profile: &Profile,
    password_hash: Option<&str>,
) -> DbResult<UserRow> {
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, password_changed, email, title_before, \
           first_name, middle_name, last_name, title_after, phone, mobile, color, is_active, \
           is_superuser, is_project_admin, is_user_manager, is_designer, is_template_editor, \
           is_guest, is_system_user, is_global_archiver, must_change_password, local_login_allowed) \
         VALUES ($1, $2, $3, CASE WHEN $3 IS NULL THEN NULL ELSE now() END, $4, $5, $6, $7, $8, \
           $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23)",
    )
    .bind(id)
    .bind(&profile.username)
    .bind(password_hash)
    .bind(&profile.email)
    .bind(&profile.title_before)
    .bind(&profile.first_name)
    .bind(&profile.middle_name)
    .bind(&profile.last_name)
    .bind(&profile.title_after)
    .bind(&profile.phone)
    .bind(&profile.mobile)
    .bind(&profile.color)
    .bind(profile.is_active)
    .bind(profile.is_superuser)
    .bind(profile.is_project_admin)
    .bind(profile.is_user_manager)
    .bind(profile.is_designer)
    .bind(profile.is_template_editor)
    .bind(profile.is_guest)
    .bind(profile.is_system_user)
    .bind(profile.is_global_archiver)
    .bind(profile.must_change_password)
    .bind(profile.local_login_allowed)
    .execute(pool)
    .await?;
    Ok(get(pool, id).await?.expect("row just inserted"))
}

/// Write the profile columns of an existing account.
pub async fn save(pool: &PgPool, id: Uuid, p: &Profile) -> DbResult<Option<UserRow>> {
    let n = sqlx::query(
        "UPDATE users SET updated = now(), username = $2, email = $3, title_before = $4, \
           first_name = $5, middle_name = $6, last_name = $7, title_after = $8, phone = $9, \
           mobile = $10, color = $11, is_active = $12, is_superuser = $13, \
           is_project_admin = $14, is_user_manager = $15, is_designer = $16, \
           is_template_editor = $17, is_guest = $18, is_system_user = $19, \
           is_global_archiver = $20, must_change_password = $21, local_login_allowed = $22 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&p.username)
    .bind(&p.email)
    .bind(&p.title_before)
    .bind(&p.first_name)
    .bind(&p.middle_name)
    .bind(&p.last_name)
    .bind(&p.title_after)
    .bind(&p.phone)
    .bind(&p.mobile)
    .bind(&p.color)
    .bind(p.is_active)
    .bind(p.is_superuser)
    .bind(p.is_project_admin)
    .bind(p.is_user_manager)
    .bind(p.is_designer)
    .bind(p.is_template_editor)
    .bind(p.is_guest)
    .bind(p.is_system_user)
    .bind(p.is_global_archiver)
    .bind(p.must_change_password)
    .bind(p.local_login_allowed)
    .execute(pool)
    .await?
    .rows_affected();
    if n == 0 {
        return Ok(None);
    }
    get(pool, id).await
}

/// Replace the password (hash in hasher notation, `None` removes it) and set the flag that
/// forces a change at the next sign-in. Also clears the second-factor failure counter.
pub async fn set_password(
    pool: &PgPool,
    id: Uuid,
    password_hash: Option<&str>,
    must_change_password: bool,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE users SET password_hash = $2, must_change_password = $3, \
           password_changed = now(), updated = now(), mfa_failures = 0 WHERE id = $1",
    )
    .bind(id)
    .bind(password_hash)
    .bind(must_change_password)
    .execute(pool)
    .await?;
    Ok(())
}

/// Store a re-hashed password without touching anything else (hash upgrades on sign-in).
pub async fn replace_hash(pool: &PgPool, id: Uuid, password_hash: &str) -> DbResult<()> {
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(password_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Record a completed sign-in. Returns the previous `last_login`.
pub async fn record_login(pool: &PgPool, id: Uuid) -> DbResult<Option<DateTime<Utc>>> {
    let prev: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
        "UPDATE users u SET last_login = now(), mfa_failures = 0 \
         FROM (SELECT id, last_login FROM users WHERE id = $1 FOR UPDATE) old \
         WHERE u.id = old.id RETURNING old.last_login",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(prev.flatten())
}

/// Take one of the `max` tries for a second factor, in one step with the check that one is
/// left. The try counts as failed until [`clear_mfa_failures`]. `false`: none is left.
pub async fn take_mfa_attempt(pool: &PgPool, id: Uuid, max: i32) -> DbResult<bool> {
    Ok(sqlx::query(
        "UPDATE users SET mfa_failures = mfa_failures + 1 WHERE id = $1 AND mfa_failures < $2",
    )
    .bind(id)
    .bind(max)
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

pub async fn clear_mfa_failures(pool: &PgPool, id: Uuid) -> DbResult<()> {
    sqlx::query("UPDATE users SET mfa_failures = 0 WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &PgPool, id: Uuid) -> DbResult<bool> {
    Ok(sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected()
        > 0)
}

/// Active superusers other than `except`.
pub async fn other_active_superusers(pool: &PgPool, except: Uuid) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE is_superuser AND is_active AND id <> $1",
    )
    .bind(except)
    .fetch_one(pool)
    .await?)
}

/// True when the user holds a part of an archive key (such users cannot be deleted).
pub async fn holds_archive_key_parts(pool: &PgPool, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM archive_key_parts WHERE user_id = $1)")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

/// Ids of users who share at least one project with `user_id` (directly or through a group),
/// including `user_id` itself.
pub async fn project_peer_ids(pool: &PgPool, user_id: Uuid) -> DbResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH my_projects AS ( \
           SELECT project_id FROM project_members WHERE user_id = $1 \
           UNION SELECT pg.project_id FROM project_groups pg \
             JOIN user_group_members gm ON gm.group_id = pg.group_id WHERE gm.user_id = $1) \
         SELECT $1 \
         UNION SELECT pm.user_id FROM project_members pm JOIN my_projects p USING (project_id) \
         UNION SELECT gm.user_id FROM project_groups pg JOIN my_projects p USING (project_id) \
           JOIN user_group_members gm ON gm.group_id = pg.group_id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

/// Sort keys accepted by [`list`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Username,
    UsernameDesc,
    Created,
    CreatedDesc,
    LastName,
    LastNameDesc,
}

impl Order {
    /// Parse an `ordering` parameter value (`username`, `-created`, …).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "username" => Order::Username,
            "-username" => Order::UsernameDesc,
            "created" => Order::Created,
            "-created" => Order::CreatedDesc,
            "last_name" | "name" => Order::LastName,
            "-last_name" | "-name" => Order::LastNameDesc,
            _ => return None,
        })
    }

    fn sql(self) -> &'static str {
        match self {
            Order::Username => "lower(u.username), u.id",
            Order::UsernameDesc => "lower(u.username) DESC, u.id",
            Order::Created => "u.created, u.id",
            Order::CreatedDesc => "u.created DESC, u.id",
            Order::LastName => "lower(coalesce(u.last_name, '')), lower(u.username), u.id",
            Order::LastNameDesc => {
                "lower(coalesce(u.last_name, '')) DESC, lower(u.username) DESC, u.id"
            }
        }
    }
}

/// List filter.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Words matched against username, names and email (all words must match).
    pub search: Option<String>,
    /// Restrict to these ids.
    pub only: Option<Vec<Uuid>>,
    pub is_active: Option<bool>,
    pub include_system_users: bool,
    pub order: Order,
}

/// A page of users: `limit + 1` rows are fetched so the caller knows whether more follow.
pub async fn list(pool: &PgPool, f: &Filter, offset: i64, limit: i64) -> DbResult<Vec<UserRow>> {
    let words: Vec<String> = f
        .search
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .map(|w| {
            format!(
                "%{}%",
                w.to_lowercase()
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        })
        .collect();
    let sql = format!(
        "{SELECT} WHERE ($1::uuid[] IS NULL OR u.id = ANY($1)) \
           AND ($2::boolean IS NULL OR u.is_active = $2) \
           AND ($3 OR NOT u.is_system_user) \
           AND NOT EXISTS (SELECT 1 FROM unnest($4::text[]) w WHERE NOT ( \
             lower(u.username) LIKE w OR lower(coalesce(u.email, '')) LIKE w \
             OR lower(concat_ws(' ', u.title_before, u.first_name, u.middle_name, u.last_name, u.title_after)) LIKE w)) \
         ORDER BY {} OFFSET $5 LIMIT $6",
        f.order.sql()
    );
    Ok(sqlx::query_as(&sql)
        .bind(f.only.as_deref())
        .bind(f.is_active)
        .bind(f.include_system_users)
        .bind(&words)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(pool)
        .await?)
}

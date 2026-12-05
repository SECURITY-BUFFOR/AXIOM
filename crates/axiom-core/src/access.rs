//! Who is calling: the user and whether superuser powers are in effect, plus the role checks
//! the reporting services share.

use crate::users::{GuestRule, User};
use crate::{ApiError, AppContext};

/// The caller of a domain operation.
#[derive(Clone, Debug)]
pub struct Caller {
    pub user: User,
    /// Admin mode (session) or an admin API token; only matters for superusers.
    pub admin_enabled: bool,
}

impl Caller {
    pub fn new(user: User, admin_enabled: bool) -> Self {
        Caller {
            user,
            admin_enabled,
        }
    }

    pub fn id(&self) -> uuid::Uuid {
        self.user.id
    }

    /// Superuser powers in effect.
    pub fn is_admin(&self) -> bool {
        self.user.is_admin(self.admin_enabled)
    }

    /// Sees and manages every project.
    pub fn is_project_admin(&self) -> bool {
        self.is_admin() || self.user.is_project_admin
    }

    /// Manages global designs.
    pub fn is_designer(&self) -> bool {
        self.is_admin() || self.user.is_designer
    }

    /// Manages finding templates.
    pub fn is_template_editor(&self) -> bool {
        self.is_admin() || self.user.is_template_editor
    }

    /// Guest restriction (never restricts project admins and superusers in admin mode).
    pub fn guest_allows(&self, ctx: &AppContext, rule: GuestRule) -> bool {
        self.is_admin() || self.user.guest_allows(ctx, rule)
    }

    /// [`Self::guest_allows`] as a permission error.
    pub fn require_guest_rule(&self, ctx: &AppContext, rule: GuestRule) -> Result<(), ApiError> {
        if self.guest_allows(ctx, rule) {
            Ok(())
        } else {
            Err(ApiError::denied())
        }
    }
}

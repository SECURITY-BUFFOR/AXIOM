//! Field definitions of designs and the data shaped by them.
//!
//! * [`Field`], [`FieldType`], [`Origin`]: the definition model and its JSON form
//!   (unknown keys are kept).
//! * [`DesignFields`]: report sections, finding fields, ordering and grouping of a design;
//!   reads v1 and v2 design objects, writes v2.
//! * [`catalogue`]: core and predefined fields, origin recomputation, the default design.
//! * [`DesignFields::validate`], [`validate_field_list`]: checks of definitions.
//! * [`normalize`]: data with exactly the defined keys.
//! * [`ValueChecker`]: lenient (saving) and strict (publishing) value checks.
//! * [`compare_fields`], [`DesignFields::compatibility_with`]: moving data between definitions.
//! * [`path`]: field paths (`a.b[3].c`).
//! * [`cwe`]: the bundled MITRE CWE catalogue.
//! * [`finding_order`]: order and grouping of findings (S07).

pub mod catalogue;
pub mod compat;
pub mod cvss_syntax;
pub mod cwe;
pub mod design;
pub mod error;
pub mod field;
pub mod finding_order;
pub mod normalize;
pub mod path;
mod schema;
pub mod validate;
pub mod values;

pub use catalogue::{Scope, default_design, recompute_origins};
pub use compat::{Incompatibility, compare_fields};
pub use design::{DesignFields, ReportSection, SortKey, SortOrder};
pub use error::{DefinitionError, DefinitionErrors};
pub use field::{Choice, Field, FieldType, Origin, fields_from_json, fields_to_json};
pub use finding_order::{FindingGroup, OrderOptions, arrange_in_groups, order_findings};
pub use normalize::{FillMode, NormalizeOptions, normalize};
pub use path::{FieldPath, PathError, PathSegment, field_at, get_value, get_value_mut, set_value};
pub use validate::{is_valid_id, parse_and_validate, validate_field_list};
pub use values::{IssueKind, ValueChecker, ValueIssue, is_empty_value};

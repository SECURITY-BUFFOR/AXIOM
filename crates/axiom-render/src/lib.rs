//! Report rendering (spec S05).
//!
//! * [`data`]: the data object templates see (formatted fields, finding groups, pentesters);
//! * [`resources`]: global assets (S02, embedded), design assets, project images and files;
//! * [`RenderHost`]: runs the template runtime bundle (S01, `web/rendering/PROTOCOL.md`) in a
//!   small pool of headless Chromium processes without network access, then sends the HTML to
//!   the WeasyPrint service ([`sidecar`]) or, without one, prints it with Chromium;
//! * [`markdown_export`]: markdown-only documents (notes PDF) through the same pipeline.
//!
//! The crate knows nothing about the database: callers build the inputs (see
//! `axiom_core::rendering`).

mod browser;
mod cache;
pub mod cdp;
pub mod data;
mod host;
pub mod markdown_export;
pub mod message;
pub mod resources;
pub mod sidecar;

pub use host::{
    HostConfig, HtmlResult, Job, ORIGIN, PdfOptions, PdfResult, RenderHost, filename_from_meta,
    pdf_file_name,
};
pub use message::{Level, Message};
pub use resources::Resources;

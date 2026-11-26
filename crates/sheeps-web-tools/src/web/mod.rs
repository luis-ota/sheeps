//! Firecrawl Local web family implementation.

pub mod adapter;
pub mod jobs;
pub mod sanitize;
pub mod url;

pub use adapter::{FirecrawlClient, JobStart, JobStatus, MapResponse, ScrapeResponse};
pub use jobs::{CrawlJob, JobRegistry};
pub use sanitize::{sanitize_text, truncate_utf8};
pub use url::{
    AddressResolver, PublicUrl, SystemResolver, canonicalize, is_public, origin_port,
    validate_final_url, validate_link, validate_public,
};

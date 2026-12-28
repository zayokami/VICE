mod asset;
mod entry;
mod problem;
mod project;
mod resource;
mod settings;
mod text;

pub use asset::AssetRange;
pub use problem::Problem;
pub use project::{
    Entry, EntryKind, Game, MANIFEST, Project, ProjectWalk, VicepfView, is_link_path,
    is_valid_entry_name, with_vicepf,
};
pub use resource::{
    RDR5_HEADER_BYTES, RSC5_HEADER_BYTES, RSC5_MAGIC, RSC7_HEADER_BYTES, RSC7_MAGIC, RSC8_MAGIC,
    Resource5, Resource5Rdr, Resource7, ResourceHeader, ZSTD_MAGIC, parse_resource_header,
    resource_size_from_flags, resource5_codec_name, resource5_type_name, rsc5_section_sizes,
};
pub use settings::{MAX_BACKGROUND_JOBS, Preferences, Recent, SettingsStore};
pub use text::TextDocument;

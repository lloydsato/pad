//! Things that turn text into other text: case, order of lines, blank space,
//! encodings, pretty-printing. None of it knows about documents or carets.

mod case;
mod convert;
mod data;
mod lines;

pub use case::{Case, change_case};
pub use convert::{Convert, Digest, convert, digest};
pub use data::{format_json, format_xml, minify_json, minify_xml};
pub use lines::{
    Blanks, Sort, SortKey, convert_indent, natural_cmp, number_in, remove_blanks, sort_lines,
    unique_lines, wrap_lines,
};

//! Re-exports the streaming JSON writer owned by `fallow-types`.

pub use fallow_types::json_writer::{
    JsonOut, serialize_value_to_string, to_compact_vec, write_compact, write_compact_to_vec,
    write_json, write_json_str, write_json_str_to_vec, write_pretty_json,
};

//! OM metadata and compression. See [codec] for complete stream examples.
//!
//! | Data | Capacity | Compress | Decompress |
//! | --- | --- | --- | --- |
//! | Integer words | [max_encoded_len](codec::vp4::max_encoded_len) | [encode](codec::vp4::encode) | [decode](codec::vp4::decode) |
//! | Float bits | [max_encoded_len32](codec::fpx::max_encoded_len32) | [encode32](codec::fpx::encode32) | [decode32](codec::fpx::decode32) |
//! | Double bits | [max_encoded_len64](codec::fpx::max_encoded_len64) | [encode64](codec::fpx::encode64) | [decode64](codec::fpx::decode64) |
//! | Fixed-width words | [packed_len](codec::packing::packed_len) | [pack](codec::packing::pack) | [unpack](codec::packing::unpack) |
//!
//! These pairs operate on slices. For OM files, [format::VariableView::parse]
//! validates a metadata record. [array::ReadPlan] and [array::WritePlan]
//! handle geometry, typed conversions, filters and LUTs. File access and
//! scheduling belong to the caller. The [encoder] and [decoder] modules
//! expose the raw ABI for foreign callers.

#![deny(unsafe_op_in_unsafe_fn)]
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

mod abi;
pub mod array;
pub mod common;
pub mod delta2d;
pub mod format;

pub use abi::compression::{om_fpx_decode, om_pfor_decode};
pub use abi::{decoder, encoder, file, variable};
pub use common::{
    divide_round_up, om_common_copy16, om_common_copy32, om_common_copy64, om_common_copy8,
    om_common_copy_double_to_int64, om_common_copy_float_to_int16,
    om_common_copy_float_to_int16_log10, om_common_copy_float_to_int32,
    om_common_copy_int16_to_float, om_common_copy_int16_to_float_log10,
    om_common_copy_int32_to_float, om_common_copy_int64_to_double, om_error_string,
    om_get_bytes_per_element, om_get_bytes_per_element_compressed, om_max, om_min, OmCompression_t,
    OmDataType_t, OmError_t, LUT_CHUNK_COUNT,
};
pub use decoder::{
    om_decoder_chunk_size, om_decoder_copy_chunk, om_decoder_decode_chunk,
    om_decoder_decode_chunks, om_decoder_init, om_decoder_init_data_read,
    om_decoder_init_index_read, om_decoder_next_data_read, om_decoder_next_index_read,
    om_decoder_read_buffer_size, OmDecoder_dataRead_t, OmDecoder_indexRead_t, OmDecoder_t,
    OmRange_t,
};
pub use encoder::{
    om_encoder_chunk_buffer_size, om_encoder_compress_chunk, om_encoder_compress_lut,
    om_encoder_compressed_chunk_buffer_size, om_encoder_count_chunks,
    om_encoder_count_chunks_in_array, om_encoder_count_nan_chunks, om_encoder_init,
    om_encoder_lut_buffer_size, OmEncoder_t,
};
pub use file::{
    om_header_size, om_header_type, om_header_write, om_header_write_size, om_trailer_read,
    om_trailer_size, om_trailer_write, OmHeaderType_t, OmTrailer_t,
};
pub use variable::{
    om_variable_chunk_index_read, om_variable_decode_chunk_index, om_variable_get_add_offset,
    om_variable_get_children, om_variable_get_children_count, om_variable_get_chunks,
    om_variable_get_compression, om_variable_get_dimensions, om_variable_get_dimensions_count,
    om_variable_get_name, om_variable_get_scalar, om_variable_get_scale_factor,
    om_variable_get_type, om_variable_init, om_variable_validate, om_variable_write_numeric_array,
    om_variable_write_numeric_array_size, om_variable_write_scalar, om_variable_write_scalar_size,
    OmHeaderV1_t, OmHeaderV3_t, OmVariableArrayV3_t, OmVariableV3_t, OmVariable_t,
};

pub mod codec;
mod codec_adapter;

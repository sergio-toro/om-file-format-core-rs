/* Public C ABI of om-file-format-core.
 * OM declarations adapted from the project-owned headers by Patrick Zippenfenig.
 * Use the default enum representation. Do not use -fshort-enums.
 *
 * Use declared enum values for arguments and initialized error slots.
 * Validate raw wire tags before converting them to enum arguments.
 * All pointers must address live, sufficiently sized storage. Initialization and
 * decode/encode calls do not take ownership. Arrays retained by an encoder or
 * decoder must remain alive and unchanged for its entire use. Inputs, outputs
 * and scratch must not alias. Scratch must be initialized and aligned to at
 * least 8 bytes; use the buffer-size queries before allocating. Each concurrent
 * operation needs separate output/scratch storage. Output may be partially
 * modified on error. These raw FFI functions are not safe parsers for arbitrary
 * pointers; validate metadata spans with om_variable_validate before access.
 */
#ifndef OM_FILE_FORMAT_CORE_H
#define OM_FILE_FORMAT_CORE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Bounded streams return consumed bytes or SIZE_MAX. No padding required. */
size_t om_pfor_decode(const void *input, size_t input_size, size_t count, void *output, unsigned bits, bool zigzag);
size_t om_fpx_decode(const void *input, size_t input_size, size_t count, void *output, unsigned bits);

/* Common */
#define LUT_CHUNK_COUNT 64

typedef enum {
    ERROR_OK = 0, // not an error
    ERROR_INVALID_COMPRESSION_TYPE = 1,
    ERROR_INVALID_DATA_TYPE = 2,
    ERROR_OUT_OF_BOUND_READ = 3,
    ERROR_NOT_AN_OM_FILE = 4,
    ERROR_DEFLATED_SIZE_MISMATCH = 5,
    ERROR_INVALID_DIMENSIONS = 6,
    ERROR_INVALID_CHUNK_DIMENSIONS = 7,
    ERROR_INVALID_READ_OFFSET = 8,
    ERROR_INVALID_READ_COUNT = 9,
    ERROR_INVALID_CUBE_OFFSET = 10,
    ERROR_INVALID_PARAMETER = 11,
} OmError_t;

const char* om_error_string(OmError_t error);

typedef enum {
    DATA_TYPE_NONE = 0,
    DATA_TYPE_INT8 = 1,
    DATA_TYPE_UINT8 = 2,
    DATA_TYPE_INT16 = 3,
    DATA_TYPE_UINT16 = 4,
    DATA_TYPE_INT32 = 5,
    DATA_TYPE_UINT32 = 6,
    DATA_TYPE_INT64 = 7,
    DATA_TYPE_UINT64 = 8,
    DATA_TYPE_FLOAT = 9,
    DATA_TYPE_DOUBLE = 10,
    DATA_TYPE_STRING = 11,
    DATA_TYPE_INT8_ARRAY = 12,
    DATA_TYPE_UINT8_ARRAY = 13,
    DATA_TYPE_INT16_ARRAY = 14,
    DATA_TYPE_UINT16_ARRAY = 15,
    DATA_TYPE_INT32_ARRAY = 16,
    DATA_TYPE_UINT32_ARRAY = 17,
    DATA_TYPE_INT64_ARRAY = 18,
    DATA_TYPE_UINT64_ARRAY = 19,
    DATA_TYPE_FLOAT_ARRAY = 20,
    DATA_TYPE_DOUBLE_ARRAY = 21,
    DATA_TYPE_STRING_ARRAY = 22
} OmDataType_t;

typedef enum {
    COMPRESSION_PFOR_DELTA2D_INT16 = 0, // Lossy compression using 2D delta coding and scale-factor. Only supports float and scales to 16-bit signed integer.
    COMPRESSION_FPX_XOR2D = 1, // Lossless float/double compression using 2D xor coding.
    COMPRESSION_PFOR_DELTA2D = 2, // PFor integer compression. Floating point values are scaled to 32 bit signed integers. Doubles are scaled to 64 bit signed integers.
    COMPRESSION_PFOR_DELTA2D_INT16_LOGARITHMIC = 3, // Similar to `COMPRESSION_PFOR_DELTA2D_INT16` but applies `log10(1+x)` before.
    COMPRESSION_NONE = 4
} OmCompression_t;

/* File */
typedef enum {
    OM_HEADER_INVALID = 0,
    OM_HEADER_LEGACY = 1,
    OM_HEADER_READ_TRAILER = 2,
} OmHeaderType_t;

typedef struct {
    uint8_t magic_number1;
    uint8_t magic_number2;
    uint8_t version;
    uint8_t compression_type; // OmCompression_t
    float scale_factor;
    uint64_t dim0;
    uint64_t dim1;
    uint64_t chunk0;
    uint64_t chunk1;
} OmHeaderV1_t;

typedef struct {
    uint8_t magic_number1;
    uint8_t magic_number2;
    uint8_t version;
} OmHeaderV3_t;

typedef struct {
    uint8_t magic_number1;
    uint8_t magic_number2;
    uint8_t version;
    uint8_t reserved;
    uint32_t reserved2; // can later be used for a 32 bit hash. E.g. xxhash
    uint64_t root_offset;
    uint64_t root_size;
} OmTrailer_t;

size_t om_header_size(void);

size_t om_trailer_size(void);

size_t om_header_write_size(void);

OmHeaderType_t om_header_type(const void* src);

bool om_trailer_read(const void* src, uint64_t* offset, uint64_t* size);

void om_header_write(void* dest);

void om_trailer_write(void* dest, uint64_t offset, uint64_t size);

/* Variable */
typedef struct {
    uint8_t data_type; // OmDataType_t
    uint8_t compression_type; // OmCompression_t
    uint16_t name_size; // maximum 65k characters in name strings
    uint32_t children_count;
} OmVariableV3_t;

typedef struct {
    uint8_t data_type; // OmDataType_t
    uint8_t compression_type; // OmCompression_t
    uint16_t name_size; // maximum 65k characters in name strings
    uint32_t children_count;
    uint64_t lut_size;
    uint64_t lut_offset;
    uint64_t dimension_count;
    float scale_factor;
    float add_offset;
} OmVariableArrayV3_t;

typedef void* OmVariable_t;

/* Returned pointers borrow the supplied metadata buffer. Names are not NUL-terminated. */
const OmVariable_t* om_variable_init(const void* src);

const char* om_variable_get_name(const OmVariable_t* variable, uint16_t* length);

OmDataType_t om_variable_get_type(const OmVariable_t* variable);

OmCompression_t om_variable_get_compression(const OmVariable_t* variable);

float om_variable_get_scale_factor(const OmVariable_t* variable);

float om_variable_get_add_offset(const OmVariable_t* variable);

uint64_t om_variable_get_dimensions_count(const OmVariable_t* variable);

const uint64_t* om_variable_get_dimensions(const OmVariable_t* variable);

const uint64_t* om_variable_get_chunks(const OmVariable_t* variable);
/* Full LUT. Add data_offset to each entry for absolute file offsets. */
OmError_t om_variable_chunk_index_read(const OmVariable_t* variable, uint64_t* offset, uint64_t* size, uint64_t* data_offset, uint64_t* entry_count);
OmError_t om_variable_decode_chunk_index(const OmVariable_t* variable, const void* input, uint64_t input_size, uint64_t* output, uint64_t output_count);

uint32_t om_variable_get_children_count(const OmVariable_t* variable);

bool om_variable_get_children(const OmVariable_t* variable, uint32_t children_offset, uint32_t children_count, uint64_t* children_offsets, uint64_t* children_sizes);

OmError_t om_variable_get_scalar(const OmVariable_t* variable, void** value, uint64_t* size);

/* Validate the entire available metadata span before calling accessors. */
OmError_t om_variable_validate(const void* src, uint64_t buffer_size);

size_t om_variable_write_scalar_size(uint16_t name_size, uint32_t children_count, OmDataType_t data_type, uint64_t string_size);

void om_variable_write_scalar(
    void* dst,
    uint16_t name_size,
    uint32_t children_count,
    const uint64_t* children_offsets,
    const uint64_t* children_sizes,
    const char* name,
    OmDataType_t data_type,
    const void* value,
    size_t string_size
);

size_t om_variable_write_numeric_array_size(uint16_t name_size, uint32_t children_count, uint64_t dimension_count);

void om_variable_write_numeric_array(void* dst, uint16_t name_size, uint32_t children_count, const uint64_t* children_offsets, const uint64_t* children_sizes, const char* name, OmDataType_t data_type, OmCompression_t compression_type, float scale_factor, float add_offset, uint64_t dimension_count, const uint64_t *dimensions, const uint64_t *chunks, uint64_t lut_size, uint64_t lut_offset);

/* Encoder */
typedef struct {
    const uint64_t *dimensions;
    const uint64_t *chunks;
    uint64_t dimension_count;
    float scale_factor;
    float add_offset;
    uint8_t data_type;
    uint8_t compression;
    uint8_t bytes_per_element;
    uint8_t bytes_per_element_compressed;
} OmEncoder_t;

/* Retains dimensions/chunks pointers. Allocate buffers using the queries below. */
OmError_t om_encoder_init(OmEncoder_t* encoder, float scale_factor, float add_offset, OmCompression_t compression, OmDataType_t data_type, const uint64_t* dimensions, const uint64_t* chunks, uint64_t dimension_count);

uint64_t om_encoder_count_chunks(const OmEncoder_t* encoder);

uint64_t om_encoder_count_chunks_in_array(const OmEncoder_t* encoder, const uint64_t* array_count);
/* Whole floating-point chunks only. On success repeat the current LUT offset. */
OmError_t om_encoder_count_nan_chunks(const OmEncoder_t* encoder, const uint64_t* array_dimensions, uint64_t array_dimension_count, uint64_t chunk_index, uint64_t* number_of_chunks);

uint64_t om_encoder_chunk_buffer_size(const OmEncoder_t* encoder);

uint64_t om_encoder_compressed_chunk_buffer_size(const OmEncoder_t* encoder);

uint64_t om_encoder_lut_buffer_size(const uint64_t* lookUpTable, uint64_t lookUpTableCount);

uint64_t om_encoder_compress_lut(const uint64_t* lookUpTable, uint64_t lookUpTableCount, uint8_t* out, uint64_t size_of_compressed_lut);

uint64_t om_encoder_compress_chunk(const OmEncoder_t* encoder, const void* array, const uint64_t* arrayDimensions, const uint64_t* arrayOffset, const uint64_t* arrayCount, uint64_t chunkIndex, uint64_t chunkIndexOffsetInThisArray, uint8_t* out, uint8_t* chunkBuffer);

/* Decoder */
typedef struct {
    uint64_t lowerBound;
    uint64_t upperBound;
} OmRange_t;

typedef struct {
    uint64_t offset;
    uint64_t count;
    OmRange_t indexRange;
    OmRange_t chunkIndex;
    OmRange_t nextChunk;
} OmDecoder_indexRead_t;

typedef OmDecoder_indexRead_t OmDecoder_dataRead_t;

typedef struct {
    uint64_t dimensions_count;
    uint64_t io_size_merge;
    uint64_t io_size_max;
    uint64_t lut_chunk_length;
    uint64_t lut_start;
    uint64_t number_of_chunks;
    const uint64_t* dimensions;
    const uint64_t* chunks;
    const uint64_t* read_offset;
    const uint64_t* read_count;
    const uint64_t* cube_dimensions;
    const uint64_t* cube_offset;
    float scale_factor;
    float add_offset;
    uint8_t data_type;
    uint8_t compression;
    uint8_t bytes_per_element;
    uint8_t bytes_per_element_compressed;
} OmDecoder_t;

/* Retains metadata and range pointers; keep them live throughout traversal. */
OmError_t om_decoder_init(
    OmDecoder_t* decoder,
    const OmVariable_t* variable,
    uint64_t dimension_count,
    const uint64_t* read_offset,
    const uint64_t* read_count,
    const uint64_t* cube_offset,
    const uint64_t* cube_dimensions,
    uint64_t io_size_merge,
    uint64_t io_size_max
);

void om_decoder_init_index_read(const OmDecoder_t* decoder, OmDecoder_indexRead_t *indexRead);

bool om_decoder_next_index_read(const OmDecoder_t* decoder, OmDecoder_indexRead_t* index_read);

void om_decoder_init_data_read(OmDecoder_dataRead_t *data_read, const OmDecoder_indexRead_t *index_read);

/* False means completion or failure: always inspect error after iteration stops. */
bool om_decoder_next_data_read(const OmDecoder_t *decoder, OmDecoder_dataRead_t* dataRead, const void* indexData, uint64_t indexDataCount, OmError_t* error);

uint64_t om_decoder_read_buffer_size(const OmDecoder_t* decoder);

/* dataCount is exact. For zero-byte V3 floating batches skip I/O and call
 * with NULL data to reconstruct NaNs. Empty and nonempty batches are separate. */
bool om_decoder_decode_chunks(const OmDecoder_t *decoder, OmRange_t chunkIndex, const void *data, uint64_t dataCount, void *into, void *chunkBuffer, OmError_t* error);

/* Split decoding for callers that keep decompressed chunks.
 * om_decoder_decode_chunk decompresses one whole chunk into `out` in its stored word type (8-byte aligned,
 * om_decoder_chunk_size bytes) and reports the consumed input bytes. om_decoder_copy_chunk converts and copies
 * those words into the output cube. Both together equal om_decoder_decode_chunks for that chunk. */
uint64_t om_decoder_chunk_size(const OmDecoder_t* decoder, uint64_t chunk);
bool om_decoder_decode_chunk(const OmDecoder_t *decoder, uint64_t chunk, const void *data, uint64_t dataCount, void *out, uint64_t outCount, uint64_t *consumed, OmError_t* error);
bool om_decoder_copy_chunk(const OmDecoder_t *decoder, uint64_t chunk, const void *src, uint64_t srcCount, void *into, OmError_t* error);

/* Additional exported core helpers. */
size_t om_decoder_size(void);
void om_common_copy_float_to_int16_log10(uint64_t length, float scale_factor, const void* src, void* dst);
void om_common_copy_int16_to_float_log10(uint64_t length, float scale_factor, const void* src, void* dst);

#ifdef __cplusplus
}
#endif
#endif /* OM_FILE_FORMAT_CORE_H */

//! Raw decoder state and C entry points. Selection and traversal live in [crate::array].
use core::ffi::c_void;
use core::mem::size_of;
use core::slice;

use crate::common::{
    om_get_bytes_per_element, om_get_bytes_per_element_compressed, OmCompression_t, OmDataType_t,
    OmError_t,
};
use crate::variable::Header;

use crate::array::{self, Axes, Axis, Extents, IoLimits, Lut};
use core::ops::Range;

/// Matches C's decoder state: 112 bytes on supported 64-bit targets, 88 on wasm32.
#[repr(C)]
pub struct OmDecoder_t {
    pub dimensions_count: u64,
    pub io_size_merge: u64,
    pub io_size_max: u64,
    pub lut_chunk_length: u64,
    pub lut_start: u64,
    pub number_of_chunks: u64,
    pub dimensions: *const u64,
    pub chunks: *const u64,
    pub read_offset: *const u64,
    pub read_count: *const u64,
    pub cube_dimensions: *const u64,
    pub cube_offset: *const u64,
    pub scale_factor: f32,
    pub add_offset: f32,
    pub data_type: u8,
    pub compression: u8,
    pub bytes_per_element: u8,
    pub bytes_per_element_compressed: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OmRange_t {
    pub lowerBound: u64,
    pub upperBound: u64,
}

/// Index/data batching state, 64 bytes on supported targets.
#[repr(C)]
pub struct OmDecoder_indexRead_t {
    pub offset: u64,
    pub count: u64,
    pub indexRange: OmRange_t,
    pub chunkIndex: OmRange_t,
    pub nextChunk: OmRange_t,
}

pub type OmDecoder_dataRead_t = OmDecoder_indexRead_t;

/// Size of caller-owned decoder storage for this target's C ABI.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub extern "C" fn om_decoder_size() -> usize {
    size_of::<OmDecoder_t>()
}

// ─── Size assertions ────────────────────────────────────────────────────────

const _: () = assert!(size_of::<OmRange_t>() == 16);
const _: () = assert!(size_of::<OmDecoder_indexRead_t>() == 64);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<OmDecoder_t>() == 112);
#[cfg(target_arch = "wasm32")]
const _: () = assert!(size_of::<OmDecoder_t>() == 88);

// ─── Internal helpers ────────────────────────────────────────────────────────

struct BorrowedAxes<'a> {
    dimensions: &'a [[u8; 8]],
    chunks: &'a [[u8; 8]],
    offsets: &'a [u64],
    counts: &'a [u64],
    cube_offsets: Option<&'a [u64]>,
    cube_dimensions: Option<&'a [u64]>,
}

impl Axes for BorrowedAxes<'_> {
    fn rank(&self) -> usize {
        self.dimensions.len()
    }
    #[inline(always)]
    fn axis(&self, i: usize) -> Axis {
        let count = self.counts[i];
        Axis {
            dimension: u64::from_ne_bytes(self.dimensions[i]),
            chunk: u64::from_ne_bytes(self.chunks[i]),
            offset: self.offsets[i],
            count,
            cube_offset: self.cube_offsets.map_or(0, |v| v[i]),
            cube_dimension: self.cube_dimensions.map_or(count, |v| v[i]),
        }
    }
}

impl OmDecoder_t {
    // SAFETY: all non-null arrays must cover the checked rank and remain
    // live for the borrow. Only the embedded metadata may be unaligned.
    #[inline]
    unsafe fn axes(&self) -> BorrowedAxes<'_> {
        let n = self.dimensions_count as usize;
        unsafe {
            BorrowedAxes {
                dimensions: slice::from_raw_parts(self.dimensions.cast(), n),
                chunks: slice::from_raw_parts(self.chunks.cast(), n),
                offsets: slice::from_raw_parts(self.read_offset, n),
                counts: slice::from_raw_parts(self.read_count, n),
                cube_offsets: (!self.cube_offset.is_null())
                    .then(|| slice::from_raw_parts(self.cube_offset, n)),
                cube_dimensions: (!self.cube_dimensions.is_null())
                    .then(|| slice::from_raw_parts(self.cube_dimensions, n)),
            }
        }
    }

    /// Snapshot a caller-owned decoder for a native traversal.
    ///
    /// # Safety
    /// Use a successfully initialized, unchanged decoder. All arrays retained
    /// by the decoder must still be live for this call.
    pub unsafe fn to_read_plan(&self) -> Result<array::ReadPlan, OmError_t> {
        // SAFETY: validated shape and selection arrays are live until copied.
        let borrowed = unsafe { self.axes() };
        let mut axes = Vec::new();
        axes.try_reserve_exact(borrowed.rank())
            .map_err(|_| OmError_t::ERROR_INVALID_DIMENSIONS)?;
        axes.extend((0..borrowed.rank()).map(|i| borrowed.axis(i)));
        let (data_type, compression) =
            crate::codec_adapter::array_tags(self.data_type, self.compression)?;
        let samples =
            array::Samples::new(data_type, compression, self.scale_factor, self.add_offset)?;
        let location = if self.lut_chunk_length == 0 {
            None
        } else {
            // Initialization checked the terminal entry and exact slot size.
            let slots = (self.number_of_chunks + 1).div_ceil(crate::LUT_CHUNK_COUNT);
            Some((self.lut_start, self.lut_chunk_length * slots))
        };
        array::ReadPlan::from_axes(axes, samples, location, self.limits())
    }

    fn lut(&self) -> Lut {
        Lut {
            start: self.lut_start,
            chunks: self.number_of_chunks,
            slot_len: self.lut_chunk_length,
        }
    }

    fn limits(&self) -> IoLimits {
        IoLimits {
            max: self.io_size_max,
            merge: self.io_size_merge,
        }
    }
}

impl From<OmRange_t> for Range<u64> {
    fn from(r: OmRange_t) -> Self {
        r.lowerBound..r.upperBound
    }
}
impl From<Range<u64>> for OmRange_t {
    fn from(r: Range<u64>) -> Self {
        Self {
            lowerBound: r.start,
            upperBound: r.end,
        }
    }
}

/// # Safety
/// Provide aligned, writable decoder storage disjoint from a complete validated variable
/// record and the selection arrays. Each non-null array must contain dimension_count
/// aligned u64s. Keep all inputs alive and unchanged throughout traversal.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_init(
    decoder: *mut OmDecoder_t,
    variable: *const c_void,
    dimension_count: u64,
    read_offset: *const u64,
    read_count: *const u64,
    cube_offset: *const u64,
    cube_dimensions: *const u64,
    io_size_merge: u64,
    io_size_max: u64,
) -> OmError_t {
    if decoder.is_null()
        || variable.is_null()
        || (dimension_count > 0 && (read_offset.is_null() || read_count.is_null()))
    {
        return OmError_t::ERROR_INVALID_PARAMETER;
    }
    if dimension_count == 0 || crate::codec_adapter::span(dimension_count, 8).is_err() {
        return OmError_t::ERROR_INVALID_DIMENSIONS;
    }

    // SAFETY: the caller retains a validated record, including all
    // shape columns. Copy the header once and borrow only those columns.
    let Some(header) = (unsafe { Header::read(variable) }) else {
        return OmError_t::ERROR_INVALID_PARAMETER;
    };
    let (dimensions, chunks) = header.axes(variable);
    let (rank, data_type_raw, compression_raw, scale_factor, add_offset, location) = match header {
        Header::Legacy(h) => (
            2,
            OmDataType_t::DATA_TYPE_FLOAT_ARRAY as u8,
            h.compression(),
            h.scale_factor,
            0.0,
            None,
        ),
        Header::Array(a) => (
            a.dimension_count,
            a.data_type,
            a.compression_type,
            a.scale_factor,
            a.add_offset,
            Some((a.lut_offset, a.lut_size)),
        ),
        Header::Scalar(_) => return OmError_t::ERROR_INVALID_DATA_TYPE,
    };
    if dimension_count != rank {
        return OmError_t::ERROR_INVALID_DIMENSIONS;
    }

    let mut state = OmDecoder_t {
        number_of_chunks: 0,
        scale_factor,
        add_offset,
        dimensions,
        dimensions_count: dimension_count,
        chunks,
        read_offset,
        read_count,
        cube_offset,
        cube_dimensions,
        lut_chunk_length: 0,
        lut_start: 0,
        io_size_merge,
        io_size_max,
        data_type: data_type_raw,
        compression: compression_raw,
        bytes_per_element: 0,
        bytes_per_element_compressed: 0,
    };
    // SAFETY: rank matches the metadata and bounds every supplied selection array.
    let axes = unsafe { state.axes() };
    let extents = match Extents::check(&axes) {
        Ok(value) => value,
        Err(e) => return e,
    };
    let lut = match Lut::new(extents.chunks, location) {
        Ok(value) => value,
        Err(e) => return e,
    };
    state.number_of_chunks = extents.chunks;
    state.lut_start = lut.start;
    state.lut_chunk_length = lut.slot_len;
    // Publish metadata and zero widths even on invalid types, as required by the ABI.
    // SAFETY: initialize the caller's exclusive storage before borrowing it.
    let dec = unsafe {
        decoder.write(state);
        &mut *decoder
    };
    let mut error = OmError_t::ERROR_OK;
    let data_type = match OmDataType_t::try_from(data_type_raw) {
        Ok(value) => value,
        Err(()) => return OmError_t::ERROR_INVALID_DATA_TYPE,
    };
    dec.bytes_per_element = om_get_bytes_per_element(data_type, &mut error);
    let compression = match OmCompression_t::try_from(compression_raw) {
        Ok(value) => value,
        Err(()) => {
            // C's default compression branch returns the uncompressed element
            // width after setting ERROR_INVALID_COMPRESSION_TYPE.
            dec.bytes_per_element_compressed = dec.bytes_per_element;
            return OmError_t::ERROR_INVALID_COMPRESSION_TYPE;
        }
    };
    dec.bytes_per_element_compressed =
        om_get_bytes_per_element_compressed(data_type, compression, &mut error);
    if let Err(e) = extents
        .check_bytes(dec.bytes_per_element)
        .and_then(|()| lut.validate(location.map(|(_, len)| len)))
    {
        return e;
    }
    error
}

/// # Safety
/// Use a successfully initialized decoder with live inputs and separate aligned, writable
/// index state.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_init_index_read(
    decoder: *const OmDecoder_t,
    index_read: *mut OmDecoder_indexRead_t,
) {
    if decoder.is_null() || index_read.is_null() {
        return;
    }
    // SAFETY: initialized state and all retained arrays are live.
    let axes = unsafe { (*decoder).axes() };
    let first = array::first_run(&axes);
    let empty = OmRange_t {
        lowerBound: 0,
        upperBound: 0,
    };
    let state = OmDecoder_indexRead_t {
        offset: 0,
        count: 0,
        indexRange: empty,
        chunkIndex: empty,
        nextChunk: first.into(),
    };
    // SAFETY: the caller provided exclusive, possibly uninitialized storage.
    unsafe { index_read.write(state) };
}

/// # Safety
/// Use the decoder and exclusive index state from om_decoder_init_index_read. Retained
/// arrays and metadata must still be live.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_next_index_read(
    decoder: *const OmDecoder_t,
    index_read: *mut OmDecoder_indexRead_t,
) -> bool {
    if decoder.is_null() || index_read.is_null() {
        return false;
    }
    // SAFETY: live inputs and exclusive, initialized traversal state.
    let (dec, ir) = unsafe { (&*decoder, &mut *index_read) };
    if ir.nextChunk.lowerBound >= ir.nextChunk.upperBound {
        return false;
    }
    // SAFETY: decoder initialization validated all retained arrays.
    let axes = unsafe { dec.axes() };

    let mut next = ir.nextChunk.into();
    let Some(request) = array::next_index(&axes, dec.lut(), dec.limits(), &mut next) else {
        return false;
    };
    ir.chunkIndex = ir.nextChunk;
    ir.nextChunk = next.into();
    ir.indexRange = request.chunks.into();
    ir.offset = request.bytes.start;
    ir.count = request.bytes.end - request.bytes.start;
    true
}

/// # Safety
/// Use the current successful index result and separate aligned, writable data state.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_init_data_read(
    data_read: *mut OmDecoder_dataRead_t,
    index_read: *const OmDecoder_indexRead_t,
) {
    if data_read.is_null() || index_read.is_null() {
        return;
    }
    // SAFETY: the caller supplied the current live index result.
    let ir = unsafe { &*index_read };
    let state = OmDecoder_dataRead_t {
        offset: 0,
        count: 0,
        indexRange: ir.indexRange,
        chunkIndex: OmRange_t {
            lowerBound: 0,
            upperBound: 0,
        },
        nextChunk: ir.chunkIndex,
    };
    // SAFETY: the caller provided exclusive, possibly uninitialized storage.
    unsafe { data_read.write(state) };
}

/// # Safety
/// Use exclusive data state initialized for this decoder and a readable index_data_size
/// byte span from its current index result. A non-null error output must be aligned,
/// writable and disjoint. Check it after iteration stops.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_next_data_read(
    decoder: *const OmDecoder_t,
    data_read: *mut OmDecoder_dataRead_t,
    index_data: *const c_void,
    index_data_size: u64,
    error: *mut OmError_t,
) -> bool {
    if decoder.is_null() || data_read.is_null() {
        return false;
    }
    let fail = |code| {
        if !error.is_null() {
            // SAFETY: this is a disjoint writable output, possibly uninitialized.
            unsafe { error.write(code) };
        }
        false
    };
    if index_data.is_null() || crate::codec_adapter::span(index_data_size, 1).is_err() {
        return fail(OmError_t::ERROR_INVALID_PARAMETER);
    }
    // SAFETY: live inputs and exclusive, initialized traversal state.
    let (dec, dr) = unsafe { (&*decoder, &mut *data_read) };

    if dr.nextChunk.lowerBound >= dr.nextChunk.upperBound {
        return false;
    }

    // SAFETY: the caller supplies the readable index span, checked above
    // for null and addressability. All subsequent LUT accesses use slices.
    let index = unsafe { slice::from_raw_parts(index_data.cast::<u8>(), index_data_size as usize) };
    // SAFETY: the decoder still owns a borrow of the validated shape.
    let axes = unsafe { dec.axes() };
    dr.chunkIndex.lowerBound = dr.nextChunk.lowerBound;
    let mut next = dr.nextChunk.into();
    let result = array::next_batch(
        &axes,
        &mut array::Offsets::new(dec.lut(), index, dr.indexRange.lowerBound),
        dec.limits(),
        dr.indexRange.upperBound,
        &mut next,
    );
    dr.nextChunk = next.into();
    match result {
        Ok((request, _)) => {
            dr.offset = request.bytes.start;
            dr.count = request.bytes.end - request.bytes.start;
            dr.chunkIndex = request.chunks.into();
            true
        }
        Err(value) => fail(value),
    }
}

/// # Safety
/// Use a successfully initialized decoder whose metadata is still live.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_read_buffer_size(decoder: *const OmDecoder_t) -> u64 {
    // SAFETY: a non-null decoder is initialized and live.
    let Some(dec) = (unsafe { decoder.as_ref() }) else {
        return 0;
    };
    // The ABI advertises the original element width, even for quantized data.
    // SAFETY: the chunk column covers the rank checked during initialization.
    unsafe { super::scratch_size(dec.chunks, dec.dimensions_count, dec.bytes_per_element) }
}

/// # Safety
/// Use a valid chunk range for this initialized decoder. The input must cover data_size
/// bytes or be null for a zero-byte V3 floating-point batch. Provide a typed,
/// writable destination covering the configured output cube
/// and initialized 8-byte-aligned scratch of om_decoder_read_buffer_size() bytes. A
/// non-null error pointer must refer to an initialized, writable error. All mutable
/// buffers must be exclusive and disjoint from inputs. Failure can leave partial output.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_decode_chunks(
    decoder: *const OmDecoder_t,
    chunk: OmRange_t,
    data: *const c_void,
    data_size: u64,
    into: *mut c_void,
    chunk_buffer: *mut c_void,
    error: *mut OmError_t,
) -> bool {
    if decoder.is_null() {
        return false;
    }
    // SAFETY: initialized decoder and optional, initialized error slot
    // are disjoint from all buffers for the duration of this call.
    let (dec, error) = unsafe { (&*decoder, error.as_mut()) };
    let prior = error.as_deref().copied().unwrap_or(OmError_t::ERROR_OK);
    let fail = |code| {
        if let Some(slot) = error {
            *slot = code;
        }
        false
    };
    let (data_type, compression) =
        match crate::codec_adapter::array_tags(dec.data_type, dec.compression) {
            Ok(tags) => tags,
            Err(e) => return fail(e),
        };
    let nan = data_size == 0 && dec.lut_chunk_length != 0 && data_type.is_float_array();
    if (data.is_null() && !nan)
        || into.is_null()
        || chunk_buffer.is_null()
        || !chunk_buffer.cast::<u64>().is_aligned()
        || chunk.lowerBound > chunk.upperBound
        || chunk.upperBound > dec.number_of_chunks
        || crate::codec_adapter::span(data_size, 1).is_err()
    {
        return fail(OmError_t::ERROR_INVALID_PARAMETER);
    }
    let input = if nan {
        &[][..]
    } else {
        // SAFETY: nonempty streams have a non-null, addressable input span.
        unsafe { slice::from_raw_parts(data.cast::<u8>(), data_size as usize) }
    };
    let into_ptr = into as *mut u8;
    // SAFETY: the decoder retains the live selection and metadata.
    let axes = unsafe { dec.axes() };
    let encoding = match crate::codec_adapter::Encoding::new(data_type, compression) {
        Ok(value) => value,
        Err(value) => return fail(value),
    };

    let empty = axes.counts.contains(&0);
    let mut pos: u64 = 0;
    for chunk_num in chunk.lowerBound..chunk.upperBound {
        if !nan && pos >= data_size {
            return fail(OmError_t::ERROR_DEFLATED_SIZE_MISMATCH);
        }
        if prior != OmError_t::ERROR_OK {
            return false;
        }
        let region = array::Region::read(&axes, chunk_num, empty);
        // SAFETY: the checked chunk shape bounds this initialized scratch span.
        let scratch = unsafe {
            slice::from_raw_parts_mut(
                chunk_buffer.cast::<u8>(),
                region.elements() * usize::from(encoding.width()),
            )
        };
        let consumed = region.decode(
            encoding,
            &input[pos as usize..],
            scratch,
            array::Boundary::Prefix,
            |runs, src| {
                // SAFETY: the caller supplies the entire typed cube, possibly
                // uninitialized, disjoint from the decoded scratch rectangle.
                unsafe {
                    encoding.decode_runs(
                        runs,
                        dec.scale_factor,
                        dec.add_offset,
                        src.as_ptr(),
                        into_ptr,
                    )
                }
            },
        );
        let consumed = match consumed {
            Ok(value) => value,
            Err(value) => return fail(value),
        };
        let Some(next) = pos.checked_add(consumed as u64).filter(|&n| n <= data_size) else {
            return fail(OmError_t::ERROR_DEFLATED_SIZE_MISMATCH);
        };
        pos = next;
    }

    if pos != data_size {
        return fail(OmError_t::ERROR_DEFLATED_SIZE_MISMATCH);
    }
    true
}

/// Bytes of one decompressed chunk in its stored word type, as written by
/// [om_decoder_decode_chunk]. Edge chunks are smaller. Returns 0 on invalid input.
///
/// # Safety
/// Use a successfully initialized decoder whose metadata is still live.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_chunk_size(decoder: *const OmDecoder_t, chunk: u64) -> u64 {
    // SAFETY: a non-null decoder is initialized and live.
    let Some(dec) = (unsafe { decoder.as_ref() }) else {
        return 0;
    };
    if chunk >= dec.number_of_chunks {
        return 0;
    }
    let Ok((data_type, compression)) =
        crate::codec_adapter::array_tags(dec.data_type, dec.compression)
    else {
        return 0;
    };
    let Ok(encoding) = crate::codec_adapter::Encoding::new(data_type, compression) else {
        return 0;
    };
    // SAFETY: the decoder retains the live selection and metadata.
    let axes = unsafe { dec.axes() };
    let region = array::Region::read(&axes, chunk, false);
    (region.elements() * usize::from(encoding.width())) as u64
}

/// Decompress one complete chunk into `out` in its stored word type, without
/// scaling and without copying it into an output cube. `data` starts at the
/// chunk and may continue with later chunks of a merged batch: `consumed`
/// receives the bytes of this chunk. A null `data` with `data_size` 0 fills a
/// NaN chunk of a V3 floating-point variable. Copy the words with
/// [om_decoder_copy_chunk]. Together both calls give the same output as
/// [om_decoder_decode_chunks], so callers can keep decompressed chunks.
///
/// # Safety
/// `out` must be 8-byte aligned, writable and hold `out_size` bytes, at least
/// [om_decoder_chunk_size]. The input must cover `data_size` bytes.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_decode_chunk(
    decoder: *const OmDecoder_t,
    chunk: u64,
    data: *const c_void,
    data_size: u64,
    out: *mut c_void,
    out_size: u64,
    consumed: *mut u64,
    error: *mut OmError_t,
) -> bool {
    if decoder.is_null() {
        return false;
    }
    // SAFETY: initialized decoder and optional, initialized error slot.
    let (dec, error) = unsafe { (&*decoder, error.as_mut()) };
    let fail = |code| {
        if let Some(slot) = error {
            *slot = code;
        }
        false
    };
    let (data_type, compression) =
        match crate::codec_adapter::array_tags(dec.data_type, dec.compression) {
            Ok(tags) => tags,
            Err(e) => return fail(e),
        };
    let nan = data_size == 0 && dec.lut_chunk_length != 0 && data_type.is_float_array();
    if (data.is_null() && !nan)
        || out.is_null()
        || !out.cast::<u64>().is_aligned()
        || chunk >= dec.number_of_chunks
        || crate::codec_adapter::span(data_size, 1).is_err()
        || crate::codec_adapter::span(out_size, 1).is_err()
    {
        return fail(OmError_t::ERROR_INVALID_PARAMETER);
    }
    let encoding = match crate::codec_adapter::Encoding::new(data_type, compression) {
        Ok(value) => value,
        Err(value) => return fail(value),
    };
    let input = if nan {
        &[][..]
    } else {
        // SAFETY: nonempty streams have a non-null, addressable input span.
        unsafe { slice::from_raw_parts(data.cast::<u8>(), data_size as usize) }
    };
    // SAFETY: the caller provides an exclusive, aligned output of out_size bytes.
    let scratch = unsafe { slice::from_raw_parts_mut(out.cast::<u8>(), out_size as usize) };
    // SAFETY: the decoder retains the live selection and metadata.
    let axes = unsafe { dec.axes() };
    let region = array::Region::read(&axes, chunk, false);
    match region.decompress(chunk, encoding, input, scratch) {
        Ok(n) => {
            if !consumed.is_null() {
                // SAFETY: a non-null consumed pointer is writable.
                unsafe { *consumed = n as u64 };
            }
            true
        }
        Err(e) => fail(e),
    }
}

/// Copy a chunk decompressed by [om_decoder_decode_chunk] into the output
/// cube of this decoder, converting and scaling it like
/// [om_decoder_decode_chunks]. Chunks outside the selection copy nothing.
///
/// # Safety
/// `src` must hold [om_decoder_chunk_size] bytes for this chunk, aligned for its
/// word type. `into` must be the typed output cube of the decoder, disjoint from `src`.
#[cfg_attr(feature = "c-abi", no_mangle)]
pub unsafe extern "C" fn om_decoder_copy_chunk(
    decoder: *const OmDecoder_t,
    chunk: u64,
    src: *const c_void,
    src_size: u64,
    into: *mut c_void,
    error: *mut OmError_t,
) -> bool {
    if decoder.is_null() {
        return false;
    }
    // SAFETY: initialized decoder and optional, initialized error slot.
    let (dec, error) = unsafe { (&*decoder, error.as_mut()) };
    let fail = |code| {
        if let Some(slot) = error {
            *slot = code;
        }
        false
    };
    let (data_type, compression) =
        match crate::codec_adapter::array_tags(dec.data_type, dec.compression) {
            Ok(tags) => tags,
            Err(e) => return fail(e),
        };
    let encoding = match crate::codec_adapter::Encoding::new(data_type, compression) {
        Ok(value) => value,
        Err(value) => return fail(value),
    };
    if src.is_null() || into.is_null() || chunk >= dec.number_of_chunks {
        return fail(OmError_t::ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the decoder retains the live selection and metadata.
    let axes = unsafe { dec.axes() };
    let empty = axes.counts.contains(&0);
    let region = array::Region::read(&axes, chunk, empty);
    if (src_size as u128) < (region.elements() as u128) * u128::from(encoding.width()) {
        return fail(OmError_t::ERROR_INVALID_PARAMETER);
    }
    // SAFETY: src covers the chunk; into is the decoder's typed cube.
    unsafe {
        encoding.decode_runs(
            &region,
            dec.scale_factor,
            dec.add_offset,
            src.cast::<u8>(),
            into.cast::<u8>(),
        )
    };
    true
}

// ─── Tests ───────────────────────────────────────────────────────────────────

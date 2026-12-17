//! Checked element counts and row-major geometry for an array selection.
#![forbid(unsafe_code)]

use crate::OmError_t::{self as Error, *};

#[derive(Clone, Copy)]
pub(crate) struct Axis {
    pub dimension: u64,
    pub chunk: u64,
    pub offset: u64,
    pub count: u64,
    pub cube_offset: u64,
    pub cube_dimension: u64,
}

// Native plans own their axes. ABI calls borrow validated arrays in place,
// including metadata whose dimensions are not aligned for u64.
pub(crate) trait Axes {
    fn rank(&self) -> usize;
    fn axis(&self, i: usize) -> Axis;
}

impl Axes for [Axis] {
    fn rank(&self) -> usize {
        self.len()
    }
    fn axis(&self, i: usize) -> Axis {
        self[i]
    }
}

/// Encoder sources use the file's chunk grid with their own cube strides.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub dimensions: &'a [u64],
    pub chunks: &'a [u64],
    pub cube: &'a [u64],
}

impl Axes for Source<'_> {
    fn rank(&self) -> usize {
        self.dimensions.len()
    }
    fn axis(&self, i: usize) -> Axis {
        Axis {
            dimension: self.dimensions[i],
            chunk: self.chunks[i],
            offset: 0,
            count: self.dimensions[i],
            cube_offset: 0,
            cube_dimension: self.cube[i],
        }
    }
}

pub(crate) struct Extents {
    pub chunks: u64,
    total: u64,
    pub scratch: u64,
    pub output: u64,
}

impl Extents {
    pub fn check(axes: &(impl Axes + ?Sized)) -> Result<Self, Error> {
        if axes.rank() == 0 {
            return Err(ERROR_INVALID_DIMENSIONS);
        }
        let mut extents = Self {
            chunks: 1,
            total: 1,
            scratch: 1,
            output: 1,
        };
        for i in 0..axes.rank() {
            let a = axes.axis(i);
            crate::format::check_axis(a.dimension, a.chunk)?;
            if a.offset >= a.dimension {
                return Err(ERROR_INVALID_READ_OFFSET);
            }
            if a.count > a.dimension - a.offset {
                return Err(ERROR_INVALID_READ_COUNT);
            }
            if a.cube_offset > a.cube_dimension || a.count > a.cube_dimension - a.cube_offset {
                return Err(ERROR_INVALID_CUBE_OFFSET);
            }
            extents.total =
                checked_product(extents.total, a.dimension).ok_or(ERROR_INVALID_DIMENSIONS)?;
            extents.scratch =
                checked_product(extents.scratch, a.chunk).ok_or(ERROR_INVALID_CHUNK_DIMENSIONS)?;
            extents.output = checked_product(extents.output, a.cube_dimension)
                .ok_or(ERROR_INVALID_CUBE_OFFSET)?;
            // Every factor is at most its dimension, so total bounds this product.
            extents.chunks *= a.grid();
        }
        Ok(extents)
    }

    pub fn check_bytes(&self, width: u8) -> Result<(), Error> {
        self.check_file(width)?;
        crate::codec_adapter::span(self.output, usize::from(width))
            .map_err(|_| ERROR_INVALID_DIMENSIONS)?;
        Ok(())
    }

    pub fn check_file(&self, width: u8) -> Result<(), Error> {
        // The file's logical extent is a u64. Only the selected cube and
        // one chunk must be independently addressable on this host.
        checked_product(self.total, u64::from(width)).ok_or(ERROR_INVALID_DIMENSIONS)?;
        crate::codec_adapter::span(self.scratch, usize::from(width))
            .map_err(|_| ERROR_INVALID_DIMENSIONS)?;
        Ok(())
    }
}

// Dimensions and nonempty selection ends are positive. This form only
// needs a quotient on wasm, where div_ceil also computes a remainder.
#[inline]
fn chunks_covering(end: u64, chunk: u64) -> u64 {
    if cfg!(target_arch = "wasm32") {
        debug_assert!(end != 0 && chunk != 0);
        (end - 1) / chunk + 1
    } else {
        end.div_ceil(chunk)
    }
}

// A general checked u64 product on wasm needs a wide multiply helper.
// The common case fits exactly, even if the result exceeds 32 bits.
#[inline]
pub(super) fn checked_product(a: u64, b: u64) -> Option<u64> {
    if cfg!(target_arch = "wasm32") && (a | b) <= u64::from(u32::MAX) {
        Some(a * b)
    } else {
        a.checked_mul(b)
    }
}

/// Piece of a chunk along one axis, including the clipped edge of the file.
struct Intersection {
    length: u64,
    chunk_start: u64,
    cube_start: u64,
    selected: u64,
}

impl Axis {
    #[inline]
    pub(super) fn grid(self) -> u64 {
        chunks_covering(self.dimension, self.chunk)
    }

    // first_run handles empty selections before entering the traversal.
    #[inline]
    pub(super) fn selected_chunks(self) -> core::ops::Range<u64> {
        self.offset / self.chunk..chunks_covering(self.offset + self.count, self.chunk)
    }

    #[inline]
    fn chunk_start(self, index: &mut u64) -> u64 {
        let grid = self.grid();
        let start = (*index % grid) * self.chunk;
        *index /= grid;
        start
    }

    #[inline]
    fn intersect(self, index: &mut u64) -> Intersection {
        let start = self.chunk_start(index);
        let length = self.chunk.min(self.dimension - start);
        let from = start.max(self.offset);
        let to = (start + length).min(self.offset + self.count);
        Intersection {
            length,
            chunk_start: from - start,
            // For disjoint chunks the coordinate is never used.
            cube_start: self.cube_offset + (from - self.offset).min(self.count),
            selected: to.saturating_sub(from),
        }
    }
}

/// Map selected runs of a clipped chunk to the caller's row-major cube.
/// All positions are in elements. Only the final row slices need byte offsets.
pub(crate) struct Region<'a, A: Axes + ?Sized> {
    axes: &'a A,
    plane_index: u64,
    elements: usize,
    cube_len: usize,
    width: usize,
    chunk_start: usize,
    cube_start: usize,
    cube_width: usize,
    columns: usize,
    rows: usize,
    planes: usize,
    plane_stride: (usize, usize),
}

impl<'a, A: Axes + ?Sized> Region<'a, A> {
    fn new(axes: &'a A) -> Self {
        Self {
            axes,
            plane_index: 0,
            elements: 1,
            cube_len: 1,
            width: 0,
            chunk_start: 0,
            cube_start: 0,
            cube_width: 0,
            columns: 0,
            rows: 1,
            planes: 1,
            plane_stride: (0, 0),
        }
    }

    fn include(&mut self, depth: usize, remaining: u64, part: Intersection, cube_dimension: u64) {
        if part.selected == 0 {
            self.planes = 0;
        }
        if self.planes != 0 {
            self.chunk_start += self.elements * part.chunk_start as usize;
            self.cube_start += self.cube_len * part.cube_start as usize;
            self.cube_len *= cube_dimension as usize;
            match depth {
                0 => {
                    self.width = part.length as usize;
                    self.cube_width = self.cube_len;
                    self.columns = part.selected as usize;
                }
                1 => {
                    self.rows = part.selected as usize;
                    self.plane_index = remaining;
                    self.plane_stride = (self.elements * part.length as usize, self.cube_len);
                }
                _ => self.planes *= part.selected as usize,
            }
        }
        self.elements *= part.length as usize;
    }

    // The plan has checked all products. The index is inside the chunk grid.
    #[inline]
    pub fn read(axes: &'a A, index: u64, empty: bool) -> Self {
        let mut region = Self::new(axes);
        // Empty cubes may have unaddressable inner strides. Still consume
        // any chunk explicitly requested through the ABI.
        if empty {
            region.planes = 0;
        }
        let mut remaining = index;
        for (depth, i) in (0..axes.rank()).rev().enumerate() {
            let axis = axes.axis(i);
            let part = axis.intersect(&mut remaining);
            region.include(depth, remaining, part, axis.cube_dimension);
        }
        region
    }

    pub fn cube_len(&self) -> usize {
        self.cube_len
    }

    pub fn elements(&self) -> usize {
        self.elements
    }

    // The two inner axes already determined the plane strides. Only
    // decompose coordinates when more than one outer axis remains.
    fn plane_start(&self, mut plane: usize) -> (usize, usize) {
        let (mut src, mut dst) = (self.chunk_start, self.cube_start);
        let (mut chunk_stride, mut cube_stride) = self.plane_stride;
        let mut remaining = self.plane_index;
        for i in (1..self.axes.rank().saturating_sub(2)).rev() {
            if plane == 0 {
                break;
            }
            let axis = self.axes.axis(i);
            let part = axis.intersect(&mut remaining);
            let coordinate = plane % part.selected as usize;
            src += coordinate * chunk_stride;
            dst += coordinate * cube_stride;
            plane /= part.selected as usize;
            chunk_stride *= part.length as usize;
            cube_stride *= axis.cube_dimension as usize;
        }
        (src + plane * chunk_stride, dst + plane * cube_stride)
    }

    // A single visit site keeps the row conversion inside the strided loop.
    #[inline(always)]
    pub(crate) fn for_each_run(&self, mut visit: impl FnMut(usize, usize, usize)) {
        let contiguous = self.columns == self.width && self.columns == self.cube_width;
        let runs = if contiguous { 1 } else { self.rows };
        let length = if contiguous {
            self.columns * self.rows
        } else {
            self.columns
        };
        for plane in 0..self.planes {
            let (chunk, cube) = self.plane_start(plane);
            for row in 0..runs {
                visit(
                    chunk + row * self.width,
                    cube + row * self.cube_width,
                    length,
                );
            }
        }
    }

    #[inline]
    pub fn encode(
        &self,
        encoding: crate::codec_adapter::Encoding,
        scratch: &mut [u8],
        output: &mut [u8],
        copy: impl FnOnce(&Self, &mut [u8]),
    ) -> Result<usize, Error> {
        let word = usize::from(encoding.width());
        let scratch = scratch
            .get_mut(..self.elements * word)
            .ok_or(ERROR_INVALID_PARAMETER)?;
        copy(self, scratch);
        let mut chunk = encoding.chunk(scratch)?;
        chunk.filter::<false>(self.width);
        chunk.encode(output)
    }

    #[inline]
    pub fn decode(
        &self,
        encoding: crate::codec_adapter::Encoding,
        data: &[u8],
        scratch: &mut [u8],
        boundary: Boundary,
        copy: impl FnOnce(&Self, &[u8]),
    ) -> Result<usize, Error> {
        let word = usize::from(encoding.width());
        let scratch = scratch
            .get_mut(..self.elements * word)
            .ok_or(ERROR_INVALID_PARAMETER)?;
        if data.is_empty() {
            // Only the planner or the foreign zero-byte batch can select
            // this path. Skip both the decompressor and the row filter.
            encoding.fill_nan(scratch)?;
            if self.planes != 0 {
                copy(self, scratch);
            }
            return Ok(0);
        }
        let mut chunk = encoding.chunk(scratch)?;
        let consumed = chunk.decode(data)?;
        if matches!(boundary, Boundary::Exact) && consumed != data.len() {
            return Err(ERROR_DEFLATED_SIZE_MISMATCH);
        }
        if self.planes != 0 {
            let column = (self.columns == 1 && self.planes == 1)
                .then(|| self.chunk_start + (self.rows - 1) * self.width);
            chunk.reconstruct(self.width, column);
            copy(self, scratch);
        }
        Ok(consumed)
    }
}

impl<A: Axes + ?Sized> Region<'_, A> {
    /// Elements along the innermost axis of this chunk, clipped at the file edge.
    /// Unlike `width`, this does not depend on the selection.
    fn chunk_width(&self, index: u64) -> usize {
        let axis = self.axes.axis(self.axes.rank() - 1);
        let mut remaining = index;
        let start = axis.chunk_start(&mut remaining);
        axis.chunk.min(axis.dimension - start) as usize
    }

    /// Decompress and fully reconstruct one chunk into `scratch`, without
    /// converting or copying it. Returns the consumed input bytes.
    /// The words can later be copied with [crate::codec_adapter::Encoding::decode_runs].
    #[inline]
    pub fn decompress(
        &self,
        index: u64,
        encoding: crate::codec_adapter::Encoding,
        data: &[u8],
        scratch: &mut [u8],
    ) -> Result<usize, Error> {
        let word = usize::from(encoding.width());
        let scratch = scratch
            .get_mut(..self.elements * word)
            .ok_or(ERROR_INVALID_PARAMETER)?;
        if data.is_empty() {
            encoding.fill_nan(scratch)?;
            return Ok(0);
        }
        let mut chunk = encoding.chunk(scratch)?;
        let consumed = chunk.decode(data)?;
        chunk.reconstruct(self.chunk_width(index), None);
        Ok(consumed)
    }
}

pub(crate) enum Boundary {
    /// Native reads have the exact LUT range for this chunk.
    Exact,
    /// The C ABI only passes the remainder of a merged batch.
    Prefix,
}

impl<'a> Region<'a, Source<'a>> {
    /// Map a complete global chunk onto a local source rectangle. Local
    /// indices use the same row-major grid as global indices, even for slabs.
    pub fn write(
        source: &'a Source<'a>,
        offsets: Option<&[u64]>,
        global: u64,
        mut local: u64,
        bounds: Option<(&[u64], usize)>,
    ) -> Result<Self, Error> {
        let mut region = Self::new(source);
        let mut remaining = global;
        for (depth, i) in (0..source.rank()).rev().enumerate() {
            let axis = source.axis(i);
            let file_start = axis.chunk_start(&mut remaining);
            let length = axis.chunk.min(axis.dimension - file_start);
            let start = axis.chunk_start(&mut local);
            let offset = offsets.map_or(0, |o| o[i]);
            // Check during batch preflight and on every standalone ABI call.
            // A validated native batch only needs the mapping.
            if let Some((counts, width)) = bounds {
                if offset > axis.cube_dimension || counts[i] > axis.cube_dimension - offset {
                    return Err(ERROR_INVALID_CUBE_OFFSET);
                }
                if length > counts[i].saturating_sub(start) {
                    return Err(ERROR_INVALID_READ_COUNT);
                }
                let cube_len = checked_product(region.cube_len as u64, axis.cube_dimension)
                    .ok_or(ERROR_INVALID_DIMENSIONS)?;
                if cube_len > (isize::MAX as usize / width) as u64 {
                    return Err(ERROR_INVALID_DIMENSIONS);
                }
            }
            let part = Intersection {
                length,
                chunk_start: 0,
                cube_start: offset + start,
                selected: length,
            };
            region.include(depth, remaining, part, axis.cube_dimension);
        }
        if remaining != 0 || local != 0 {
            return Err(ERROR_INVALID_READ_OFFSET);
        }
        Ok(region)
    }
}

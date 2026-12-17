//! Split decoding (decompress one chunk, then copy it) equals fused decoding.
use om_file_format_core::*;
use std::{mem::MaybeUninit, ptr::null};

const DIMS: [u64; 2] = [25, 35];
const CHUNKS: [u64; 2] = [3, 4];
const TYPE: OmDataType_t = OmDataType_t::DATA_TYPE_FLOAT_ARRAY;
const OK: OmError_t = OmError_t::ERROR_OK;

fn write_file(input: &[f32], mode: OmCompression_t, scale: f32) -> Vec<u8> {
    assert_eq!(input.len(), 25 * 35);
    // SAFETY: buffers are disjoint and fully initialized. Encoder borrows only
    // constant dimensions. Each append reserves the entire advertised capacity.
    let (enc, count, capacity, mut file) = unsafe {
        let mut enc = MaybeUninit::uninit();
        assert_eq!(
            om_encoder_init(
                enc.as_mut_ptr(),
                scale,
                0.,
                mode,
                TYPE,
                DIMS.as_ptr(),
                CHUNKS.as_ptr(),
                2
            ),
            OK
        );
        let enc = enc.assume_init();
        let mut file = vec![0; om_header_write_size()];
        om_header_write(file.as_mut_ptr().cast());
        let capacity = om_encoder_compressed_chunk_buffer_size(&enc) as usize;
        let count = om_encoder_count_chunks(&enc);
        (enc, count, capacity, file)
    };
    let mut offsets = vec![file.len() as u64];
    let mut scratch = [0u64; 6];
    for i in 0..count {
        let pos = file.len();
        file.resize(pos + capacity, 0);
        // SAFETY: a full input array, aligned scratch and capacity bytes
        // after pos are available for this chunk.
        let written = unsafe {
            om_encoder_compress_chunk(
                &enc,
                input.as_ptr().cast(),
                DIMS.as_ptr(),
                [0, 0].as_ptr(),
                DIMS.as_ptr(),
                i,
                i,
                file[pos..].as_mut_ptr(),
                scratch.as_mut_ptr().cast(),
            )
        };
        assert!((1..=capacity).contains(&(written as usize)));
        file.truncate(pos + written as usize);
        offsets.push(file.len() as u64);
    }
    let lut = file.len();
    let n = offsets.len() as u64;
    // SAFETY: offsets are complete and disjoint from the file. Each
    // writer receives its advertised capacity.
    unsafe {
        let capacity = om_encoder_lut_buffer_size(offsets.as_ptr(), n);
        file.resize(lut + capacity as usize, 0);
        let size = om_encoder_compress_lut(offsets.as_ptr(), n, file[lut..].as_mut_ptr(), capacity);
        assert!(size > 0 && size <= capacity);
        let root = lut + size as usize;
        let len = om_variable_write_numeric_array_size(1, 0, 2);
        file.resize(root + len + om_trailer_size(), 0);
        om_variable_write_numeric_array(
            file[root..].as_mut_ptr().cast(),
            1,
            0,
            null(),
            null(),
            b"t".as_ptr().cast(),
            TYPE,
            mode,
            scale,
            0.,
            2,
            DIMS.as_ptr(),
            CHUNKS.as_ptr(),
            size,
            lut as u64,
        );
        om_trailer_write(
            file[root + len..].as_mut_ptr().cast(),
            root as u64,
            len as u64,
        );
        file
    }
}

fn root(file: &[u8]) -> &[u8] {
    let trailer = &file[file.len() - format::TRAILER_SIZE..];
    let range = format::FileRange::from_trailer(trailer).unwrap();
    &file[range.offset as usize..range.end().unwrap() as usize]
}

fn read_file(file: &[u8], start: [u64; 2], shape: [u64; 2], limit: u64, split: bool) -> Vec<f32> {
    let mut output = vec![0f32; (shape[0] * shape[1]) as usize];
    let root = root(file);
    // SAFETY: root is a bounded slice from the generated file.
    assert_eq!(
        unsafe { om_variable_validate(root.as_ptr().cast(), root.len() as u64) },
        OK
    );
    assert_eq!(format::VariableView::parse(root).unwrap().name(), b"t");
    let mut scratch = [0u64; 6];
    // SAFETY: the generated FPX record, selection arrays and aligned storage
    // outlive all ABI calls. Each request is sliced to its exact byte count.
    let (decoder, mut index) = unsafe {
        let mut decoder = MaybeUninit::uninit();
        assert_eq!(
            om_decoder_init(
                decoder.as_mut_ptr(),
                root.as_ptr().cast(),
                2,
                start.as_ptr(),
                shape.as_ptr(),
                null(),
                null(),
                512,
                limit
            ),
            OK
        );
        let decoder = decoder.assume_init();
        let mut index = MaybeUninit::uninit();
        om_decoder_init_index_read(&decoder, index.as_mut_ptr());
        (decoder, index.assume_init())
    };
    let mut error = OK;
    while unsafe { om_decoder_next_index_read(&decoder, &mut index) } {
        let lut = &file[index.offset as usize..][..index.count as usize];
        // SAFETY: index is initialized and the LUT spans this request.
        let mut batch = unsafe {
            let mut batch = MaybeUninit::uninit();
            om_decoder_init_data_read(batch.as_mut_ptr(), &index);
            batch.assume_init()
        };
        while unsafe {
            om_decoder_next_data_read(
                &decoder,
                &mut batch,
                lut.as_ptr().cast(),
                index.count,
                &mut error,
            )
        } {
            let data = &file[batch.offset as usize..][..batch.count as usize];
            if split {
                // Decompress each chunk of the batch on its own, then copy it.
                let mut pos = 0u64;
                for chunk in batch.chunkIndex.lowerBound..batch.chunkIndex.upperBound {
                    let size = unsafe { om_decoder_chunk_size(&decoder, chunk) };
                    assert!(size > 0 && size <= 48);
                    let mut words = [0u64; 6];
                    let mut consumed = 0u64;
                    let rest = &data[pos as usize..];
                    // SAFETY: aligned output of 48 bytes, input spans the rest of the batch.
                    assert!(unsafe {
                        om_decoder_decode_chunk(
                            &decoder,
                            chunk,
                            if batch.count == 0 {
                                null()
                            } else {
                                rest.as_ptr().cast()
                            },
                            batch.count - pos,
                            words.as_mut_ptr().cast(),
                            48,
                            &mut consumed,
                            &mut error,
                        )
                    });
                    pos += consumed;
                    // SAFETY: words hold the chunk, output covers the selection.
                    assert!(unsafe {
                        om_decoder_copy_chunk(
                            &decoder,
                            chunk,
                            words.as_ptr().cast(),
                            size,
                            output.as_mut_ptr().cast(),
                            &mut error,
                        )
                    });
                }
                assert_eq!(pos, batch.count);
                continue;
            }
            // SAFETY: output covers the selection and data spans the batch.
            assert!(unsafe {
                om_decoder_decode_chunks(
                    &decoder,
                    batch.chunkIndex,
                    if batch.count == 0 {
                        null()
                    } else {
                        data.as_ptr().cast()
                    },
                    batch.count,
                    output.as_mut_ptr().cast(),
                    scratch.as_mut_ptr().cast(),
                    &mut error,
                )
            });
        }
        assert_eq!(error, OK);
    }
    output
}

#[test]
fn split_decode_matches_fused_decode() {
    let input: Vec<f32> = (0..875u32)
        .map(|i| ((i.wrapping_mul(2654435761) % 1000) as f32) / 7. - 50.)
        .collect();
    for (mode, scale) in [
        (OmCompression_t::COMPRESSION_FPX_XOR2D, 1.),
        (OmCompression_t::COMPRESSION_PFOR_DELTA2D_INT16, 20.),
        (
            OmCompression_t::COMPRESSION_PFOR_DELTA2D_INT16_LOGARITHMIC,
            20.,
        ),
    ] {
        let file = write_file(&input, mode, scale);
        for (start, shape) in [
            ([0, 0], [25, 35]),
            ([7, 0], [1, 35]),
            ([0, 13], [25, 1]),
            ([5, 9], [11, 17]),
            ([24, 34], [1, 1]),
            ([22, 30], [3, 5]),
        ] {
            for limit in [1, 64, 65536] {
                let fused = read_file(&file, start, shape, limit, false);
                let split = read_file(&file, start, shape, limit, true);
                assert_eq!(
                    fused.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    split.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "{mode:?} {start:?} {shape:?} {limit}"
                );
            }
        }
    }
}

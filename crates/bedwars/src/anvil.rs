//! Legacy Anvil (1.8.9 `.mca`) reader → modern arena snapshot.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::{GzDecoder, ZlibDecoder};
use pumpkin_nbt::Nbt;
use pumpkin_nbt::deserializer::NbtReadHelperJava;
use rustc_hash::FxHashMap;
use thiserror::Error;

use crate::arena::{Arena, BlockPos3};
use crate::catalog::BwBlock;
use crate::legacy::{self, to_bw_block};
use crate::map::MapConfig;

const SECTOR: usize = 4096;
const HEADER: usize = SECTOR * 2;

#[derive(Debug, Error)]
pub enum AnvilError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("nbt: {0}")]
    Nbt(#[from] pumpkin_nbt::Error),
    #[error("invalid region header")]
    Header,
    #[error("unknown compression {0}")]
    Compression(u8),
}

/// Load `region/r.*.mca` under `dir` into an arena. Returns `None` if no regions exist.
#[must_use]
pub fn try_load_arena(dir: &Path, map: &MapConfig) -> Option<Arena> {
    let region_dir = if dir.join("region").is_dir() {
        dir.join("region")
    } else {
        dir.to_path_buf()
    };
    let entries = std::fs::read_dir(&region_dir).ok()?;
    let mut blocks = FxHashMap::default();
    let mut any = false;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("mca") {
            continue;
        }
        if let Ok(chunk_blocks) = read_region(&path) {
            any = true;
            blocks.extend(chunk_blocks);
        }
    }
    if !any {
        return None;
    }
    let mut arena = Arena::new(blocks, map.void_y);
    paint_team_beds(&mut arena, map);
    Some(arena)
}

/// 1.8.9 beds have no team colour. Assign each bed to the nearest configured island.
pub fn paint_team_beds(arena: &mut Arena, map: &MapConfig) {
    let beds: Vec<_> = arena
        .original
        .iter()
        .filter(|(_, block)| block.is_bed())
        .map(|(pos, block)| (*pos, *block))
        .collect();
    for (pos, block) in beds {
        let color = nearest_island(map, pos);
        let painted = match block {
            BwBlock::Bed(_) => BwBlock::Bed(color),
            BwBlock::BedHead(_) => BwBlock::BedHead(color),
            other => other,
        };
        arena.original.insert(pos, painted);
        arena.live.insert(pos, painted);
    }
}

fn nearest_island(map: &MapConfig, pos: BlockPos3) -> crate::team::TeamColor {
    crate::team::TeamColor::ALL
        .into_iter()
        .min_by_key(|color| {
            let bed = map.team(*color).bed.block();
            let dx = bed.0 - pos.0;
            let dz = bed.2 - pos.2;
            dx.saturating_mul(dx) + dz.saturating_mul(dz)
        })
        .unwrap_or(crate::team::TeamColor::Red)
}

pub fn read_region(path: &Path) -> Result<FxHashMap<BlockPos3, BwBlock>, AnvilError> {
    let mut file = File::open(path)?;
    let mut header = vec![0u8; HEADER];
    file.read_exact(&mut header)?;
    let mut out = FxHashMap::default();
    for i in 0..1024 {
        let off = i * 4;
        let loc = u32::from_be_bytes([0, header[off], header[off + 1], header[off + 2]]);
        let size = header[off + 3] as usize;
        if loc == 0 || size == 0 {
            continue;
        }
        let start = loc as u64 * SECTOR as u64;
        file.seek(SeekFrom::Start(start))?;
        let mut len_buf = [0u8; 4];
        file.read_exact(&mut len_buf)?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len < 1 || len > size * SECTOR {
            continue;
        }
        let mut comp = [0u8; 1];
        file.read_exact(&mut comp)?;
        let mut data = vec![0u8; len.saturating_sub(1)];
        file.read_exact(&mut data)?;
        let nbt = decompress(comp[0], &data)?;
        parse_chunk(&nbt, &mut out);
    }
    Ok(out)
}

fn decompress(kind: u8, data: &[u8]) -> Result<pumpkin_nbt::NbtCompound, AnvilError> {
    let mut raw = Vec::new();
    match kind {
        1 => {
            GzDecoder::new(data).read_to_end(&mut raw)?;
        }
        2 => {
            ZlibDecoder::new(data).read_to_end(&mut raw)?;
        }
        3 => raw.extend_from_slice(data),
        other => return Err(AnvilError::Compression(other)),
    }
    let mut cursor = std::io::Cursor::new(raw);
    let mut reader = NbtReadHelperJava::new(&mut cursor);
    Ok(Nbt::read(&mut reader)?.root_tag)
}

fn parse_chunk(nbt: &pumpkin_nbt::NbtCompound, out: &mut FxHashMap<BlockPos3, BwBlock>) {
    let level = nbt.get_compound("Level").unwrap_or(nbt);
    let x_pos = level.get_int("xPos").unwrap_or(0);
    let z_pos = level.get_int("zPos").unwrap_or(0);
    let Some(sections) = level.get_list("Sections") else {
        return;
    };
    for section in sections {
        let Some(sec) = section.extract_compound() else {
            continue;
        };
        parse_section(sec, x_pos, z_pos, out);
    }
}

fn parse_section(
    sec: &pumpkin_nbt::NbtCompound,
    chunk_x: i32,
    chunk_z: i32,
    out: &mut FxHashMap<BlockPos3, BwBlock>,
) {
    let y = i32::from(sec.get_byte("Y").unwrap_or(0));
    let Some(blocks) = sec.get_byte_array("Blocks") else {
        return;
    };
    let data = sec.get_byte_array("Data").unwrap_or(&[]);
    let add = sec.get_byte_array("Add").unwrap_or(&[]);
    if blocks.len() < 4096 {
        return;
    }
    for i in 0..4096 {
        let id_lo = blocks[i] as u8;
        let id_hi = nibble(add, i).unwrap_or(0);
        let id = u16::from(id_lo) | (u16::from(id_hi) << 8);
        if id == 0 {
            continue;
        }
        let meta = nibble(data, i).unwrap_or(0);
        let dy = (i >> 8) as i32;
        let dz = ((i >> 4) & 0xF) as i32;
        let dx = (i & 0xF) as i32;
        let pos = (chunk_x * 16 + dx, y * 16 + dy, chunk_z * 16 + dz);
        let block = to_bw_block(id, meta);
        if !block.is_air() {
            out.insert(pos, block);
        }
        let _ = legacy::convert_state(id, meta);
    }
}

fn nibble(data: &[i8], index: usize) -> Option<u8> {
    let byte = *data.get(index / 2)? as u8;
    Some(if index.is_multiple_of(2) {
        byte & 0x0F
    } else {
        byte >> 4
    })
}

/// Write a tiny 1.8.9 region with a few wool/bed blocks (tests).
pub fn write_test_region(path: &Path, blocks: &[(BlockPos3, u16, u8)]) -> Result<(), AnvilError> {
    use pumpkin_nbt::compound::NbtCompound;
    use pumpkin_nbt::tag::NbtTag;

    let mut by_chunk: FxHashMap<(i32, i32), Vec<(BlockPos3, u16, u8)>> = FxHashMap::default();
    for &(pos, id, meta) in blocks {
        let cx = pos.0.div_euclid(16);
        let cz = pos.2.div_euclid(16);
        by_chunk.entry((cx, cz)).or_default().push((pos, id, meta));
    }
    let Some(((cx, cz), _)) = by_chunk.iter().next() else {
        return Ok(());
    };
    let mut locations = vec![0u8; HEADER];
    let mut body = Vec::new();
    let mut sector = 2u32;
    for i in 0..1024 {
        let local_x = (i % 32) as i32;
        let local_z = (i / 32) as i32;
        let world_cx = *cx; // single-chunk test files sit at the region's origin chunk
        let world_cz = *cz;
        let rx = world_cx.div_euclid(32);
        let rz = world_cz.div_euclid(32);
        let expected_x = rx * 32 + local_x;
        let expected_z = rz * 32 + local_z;
        let Some(list) = by_chunk.get(&(expected_x, expected_z)) else {
            continue;
        };
        let mut sections: FxHashMap<i8, ([u8; 4096], [u8; 2048])> = FxHashMap::default();
        for &(pos, id, meta) in list {
            let sy = pos.1.div_euclid(16) as i8;
            let entry = sections.entry(sy).or_insert(([0; 4096], [0; 2048]));
            let dx = pos.0.rem_euclid(16) as usize;
            let dy = pos.1.rem_euclid(16) as usize;
            let dz = pos.2.rem_euclid(16) as usize;
            let idx = dy * 256 + dz * 16 + dx;
            entry.0[idx] = id as u8;
            let n = idx / 2;
            if idx.is_multiple_of(2) {
                entry.1[n] = (entry.1[n] & 0xF0) | (meta & 0x0F);
            } else {
                entry.1[n] = (entry.1[n] & 0x0F) | ((meta & 0x0F) << 4);
            }
        }
        let mut level = NbtCompound::new();
        level.put("xPos", NbtTag::Int(expected_x));
        level.put("zPos", NbtTag::Int(expected_z));
        let mut sec_list = Vec::new();
        for (y, (bl, data)) in sections {
            let mut sec = NbtCompound::new();
            sec.put("Y", NbtTag::Byte(y));
            let blocks_i8: Vec<i8> = bl.iter().map(|b| *b as i8).collect();
            let data_i8: Vec<i8> = data.iter().map(|b| *b as i8).collect();
            sec.put("Blocks", NbtTag::ByteArray(blocks_i8.into_boxed_slice()));
            sec.put("Data", NbtTag::ByteArray(data_i8.into_boxed_slice()));
            sec_list.push(NbtTag::Compound(sec));
        }
        level.put("Sections", NbtTag::List(sec_list));
        let mut root = NbtCompound::new();
        root.put("Level", NbtTag::Compound(level));
        let uncompressed = Nbt::new(String::new(), root).write();
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &uncompressed)?;
        let compressed = encoder.finish()?;
        let mut payload = Vec::new();
        let len = (compressed.len() + 1) as u32;
        payload.extend_from_slice(&len.to_be_bytes());
        payload.push(2);
        payload.extend_from_slice(&compressed);
        let sectors = payload.len().div_ceil(SECTOR);
        payload.resize(sectors * SECTOR, 0);
        let off = i * 4;
        locations[off] = ((sector >> 16) & 0xFF) as u8;
        locations[off + 1] = ((sector >> 8) & 0xFF) as u8;
        locations[off + 2] = (sector & 0xFF) as u8;
        locations[off + 3] = sectors as u8;
        body.extend_from_slice(&payload);
        sector += sectors as u32;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut file = Vec::new();
    file.extend_from_slice(&locations);
    file.extend_from_slice(&body);
    std::fs::write(path, file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team::TeamColor;

    #[test]
    fn round_trip_wool_and_bed() {
        let dir = std::env::temp_dir().join(format!("bw-anvil-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("r.0.0.mca");
        write_test_region(
            &path,
            &[
                ((4, 70, 4), 35, 14),
                ((5, 70, 4), 35, 11),
                ((6, 70, 4), 26, 0),
                ((6, 70, 5), 26, 8),
                ((7, 70, 4), 159, 5),
                ((8, 70, 4), 95, 4),
                ((9, 70, 4), 49, 0),
                ((10, 70, 4), 121, 0),
            ],
        )
        .unwrap();
        let blocks = read_region(&path).unwrap();
        assert_eq!(
            blocks.get(&(4, 70, 4)),
            Some(&BwBlock::Wool(TeamColor::Red))
        );
        assert_eq!(
            blocks.get(&(5, 70, 4)),
            Some(&BwBlock::Wool(TeamColor::Blue))
        );
        assert_eq!(
            blocks.get(&(7, 70, 4)),
            Some(&BwBlock::Terracotta(TeamColor::Green))
        );
        assert_eq!(
            blocks.get(&(8, 70, 4)),
            Some(&BwBlock::Glass(TeamColor::Yellow))
        );
        assert_eq!(blocks.get(&(9, 70, 4)), Some(&BwBlock::Obsidian));
        assert_eq!(blocks.get(&(10, 70, 4)), Some(&BwBlock::EndStone));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

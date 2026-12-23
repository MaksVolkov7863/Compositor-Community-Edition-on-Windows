use std::collections::HashMap;
use std::sync::Arc;

pub const TILE_SIZE: usize = 256;
pub const TILE_BYTES: usize = TILE_SIZE * TILE_SIZE * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    pub const fn new(tx: i32, ty: i32) -> Self {
        Self { tx, ty }
    }

    pub fn from_pixel(x: i32, y: i32) -> Self {
        Self {
            tx: x.div_euclid(TILE_SIZE as i32),
            ty: y.div_euclid(TILE_SIZE as i32),
        }
    }
}

/// Heap-allocated 256x256 RGBA8 tile safe from stack overflow on Windows.
#[derive(Clone)]
pub struct Tile {
    pub data: Box<[u8]>,
}

impl Tile {
    pub fn new_empty() -> Self {
        Self {
            data: vec![0u8; TILE_BYTES].into_boxed_slice(),
        }
    }

    #[inline]
    pub fn get_pixel(&self, lx: usize, ly: usize) -> [u8; 4] {
        let idx = (ly * TILE_SIZE + lx) * 4;
        [
            self.data[idx],
            self.data[idx + 1],
            self.data[idx + 2],
            self.data[idx + 3],
        ]
    }

    #[inline]
    pub fn set_pixel(&mut self, lx: usize, ly: usize, rgba: [u8; 4]) {
        let idx = (ly * TILE_SIZE + lx) * 4;
        self.data[idx..idx + 4].copy_from_slice(&rgba);
    }
}

/// Sparse Copy-On-Write tile map (`Arc<Tile>`) so history snapshots share untouched tiles.
#[derive(Clone)]
pub struct TileMap {
    tiles: HashMap<TileCoord, Arc<Tile>>,
    pub width: u32,
    pub height: u32,
}

impl TileMap {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            tiles: HashMap::new(),
            width,
            height,
        }
    }

    pub fn get_tile(&self, coord: TileCoord) -> Option<&Tile> {
        self.tiles.get(&coord).map(Arc::as_ref)
    }

    pub fn get_or_create_tile_mut(&mut self, coord: TileCoord) -> &mut Tile {
        let entry = self
            .tiles
            .entry(coord)
            .or_insert_with(|| Arc::new(Tile::new_empty()));
        Arc::make_mut(entry)
    }

    pub fn active_tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn get_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let coord = TileCoord::from_pixel(x as i32, y as i32);
        let lx = (x as usize) % TILE_SIZE;
        let ly = (y as usize) % TILE_SIZE;
        self.get_tile(coord)
            .map(|t| t.get_pixel(lx, ly))
            .unwrap_or([0, 0, 0, 0])
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let coord = TileCoord::from_pixel(x as i32, y as i32);
        let lx = (x as usize) % TILE_SIZE;
        let ly = (y as usize) % TILE_SIZE;
        self.get_or_create_tile_mut(coord).set_pixel(lx, ly, rgba);
    }
}

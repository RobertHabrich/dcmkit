//! Tag trees (T.800 §B.10.2): the numbers of a grid of code blocks, with the least of each four of them,
//! and of each four of these, and so on up to one.

/// A number of the tree, as far as it is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Node {
    /// What it is, or the least that it can be.
    least: u16,
    is_known: bool,
}

/// The most rows of nodes: the widest precinct has 2 to the power of 13 code blocks a side.
const MOST_ROWS: usize = 14;

/// Where the nodes of a tree are in a list: those of the grid itself first, the one at the top last.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    /// The width of each level of nodes, and where its nodes start.
    levels: [(u32, u32); MOST_ROWS],
    depth: usize,
    len: u32,
}

impl Shape {
    /// That of a grid of `width` by `height` numbers, at most 8192 by 8192.
    pub(super) fn of(mut width: u32, mut height: u32) -> Self {
        let mut shape = Self {
            levels: [(0, 0); MOST_ROWS],
            depth: 0,
            len: 0,
        };
        if width == 0 || height == 0 {
            return shape;
        }
        for level in &mut shape.levels {
            *level = (width, shape.len);
            shape.depth += 1;
            shape.len += width * height;
            if width == 1 && height == 1 {
                break;
            }
            width = width.div_ceil(2);
            height = height.div_ceil(2);
        }
        shape
    }

    /// The number of nodes.
    pub(super) const fn len(&self) -> u32 {
        self.len
    }

    /// The number at `column` and `row` of the grid, if it is below `bound`: reads the bits that say so,
    /// and none that were read before.
    ///
    /// `nodes` are those of this tree.
    pub(super) fn decode<E>(
        &self,
        nodes: &mut [Node],
        (column, row): (u32, u32),
        bound: u16,
        mut bit: impl FnMut() -> Result<bool, E>,
    ) -> Result<Option<u16>, E> {
        let mut least = 0;
        let mut found = None;
        for (level, (width, start)) in self.levels[..self.depth].iter().enumerate().rev() {
            let at = start + (row >> level) * width + (column >> level);
            let Some(node) = nodes.get_mut(at as usize) else {
                return Ok(None);
            };
            // No number is below the least one of those around it.
            node.least = node.least.max(least);
            while !node.is_known && node.least < bound {
                if bit()? {
                    node.is_known = true;
                } else {
                    node.least += 1;
                }
            }
            least = node.least;
            found = (node.is_known && least < bound).then_some(least);
        }
        Ok(found)
    }

    /// Fills the numbers of the nodes above the grid in `numbers`, which has those of the grid first: each is
    /// the least of those below it.
    pub(super) fn fill(&self, numbers: &mut [u16]) {
        for two in self.levels[..self.depth].windows(2) {
            let &[(width, start), (wide, start_above)] = two else {
                return;
            };
            let Some((below, above)) = numbers.split_at_mut_checked(start_above as usize) else {
                return;
            };
            above.fill(u16::MAX);
            let rows = below[start as usize..].chunks(width as usize);
            for (row, numbers) in rows.enumerate() {
                for (column, number) in numbers.iter().enumerate() {
                    if let Some(least) = above.get_mut(row / 2 * wide as usize + column / 2) {
                        *least = (*least).min(*number);
                    }
                }
            }
        }
    }

    /// The way back from [`decode`](Self::decode): writes the bits that say whether the number at `column` and
    /// `row` of the grid is below `bound`, and which one it is, and none that were written before.
    ///
    /// `numbers` are those of all nodes, by [`fill`](Self::fill), and `nodes` what the bits so far say of them.
    pub(super) fn encode(
        &self,
        numbers: &[u16],
        nodes: &mut [Node],
        (column, row): (u32, u32),
        bound: u16,
        mut put: impl FnMut(bool),
    ) {
        let mut least = 0;
        for (level, (width, start)) in self.levels[..self.depth].iter().enumerate().rev() {
            let at = (start + (row >> level) * width + (column >> level)) as usize;
            let (Some(node), Some(number)) = (nodes.get_mut(at), numbers.get(at)) else {
                return;
            };
            node.least = node.least.max(least);
            while !node.is_known && node.least < bound {
                node.is_known = node.least == *number;
                put(node.is_known);
                node.least += u16::from(!node.is_known);
            }
            least = node.least;
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The bits for the numbers of a grid, each up to where it is known to be below `bound` or not: the
    /// questions that T.800 §B.10.2 describes, asked of numbers that are known.
    struct Encoder {
        values: Vec<Vec<u16>>,
        widths: Vec<usize>,
        least: Vec<Vec<u16>>,
        said: Vec<Vec<bool>>,
    }

    impl Encoder {
        fn new(width: usize, height: usize, numbers: &[u16]) -> Self {
            let mut values = vec![numbers.to_vec()];
            let mut widths = vec![width];
            let (mut width, mut height) = (width, height);
            while width * height > 1 {
                let (wide, high) = (width.div_ceil(2), height.div_ceil(2));
                let below = values.last().unwrap();
                let mut above = vec![u16::MAX; wide * high];
                for (at, value) in below.iter().enumerate() {
                    let least = &mut above[at / width / 2 * wide + at % width / 2];
                    *least = (*least).min(*value);
                }
                values.push(above);
                widths.push(wide);
                (width, height) = (wide, high);
            }
            Self {
                least: values.iter().map(|level| vec![0; level.len()]).collect(),
                said: values
                    .iter()
                    .map(|level| vec![false; level.len()])
                    .collect(),
                values,
                widths,
            }
        }

        fn encode(&mut self, column: usize, row: usize, bound: u16, bits: &mut Vec<bool>) {
            let mut least = 0;
            for level in (0..self.values.len()).rev() {
                let at = (row >> level) * self.widths[level] + (column >> level);
                least = self.least[level][at].max(least);
                while least < bound && !self.said[level][at] {
                    let is_it = self.values[level][at] == least;
                    bits.push(is_it);
                    self.said[level][at] = is_it;
                    least += u16::from(!is_it);
                }
                self.least[level][at] = least;
            }
        }
    }

    /// The example of T.800 Figure B.12, whose text has the bits of the first three numbers.
    // Covers: REQ-CODEC-0008
    #[test]
    fn the_example_of_the_standard_is_decoded() {
        let shape = Shape::of(6, 3);
        assert_eq!(shape.len(), 18 + 6 + 2 + 1);
        let mut nodes = vec![Node::default(); 27];
        let mut bits = [0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 1].iter();
        for (column, expected) in [(0, 1), (1, 3), (2, 2)] {
            let bit = || bits.next().map(|bit| *bit == 1).ok_or(());
            let found = shape.decode(&mut nodes, (column, 0), u16::MAX, bit);
            assert_eq!(found, Ok(Some(expected)));
        }
        assert_eq!(bits.next(), None);
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn the_example_of_the_standard_is_encoded() {
        let shape = Shape::of(6, 3);
        // T.800 Figure B.12 a), and the numbers of the nodes above that b) to d) have.
        let grid = [1, 3, 2, 3, 2, 3, 2, 2, 1, 4, 3, 2, 2, 2, 2, 2, 1, 2];
        let mut numbers = [&grid[..], &[0; 9]].concat();
        shape.fill(&mut numbers);
        assert_eq!(numbers[18..], [1, 1, 2, 2, 2, 1, 1, 1, 1]);
        let (mut nodes, mut bits) = (vec![Node::default(); 27], vec![]);
        for column in 0..3 {
            let put = |bit| bits.push(u8::from(bit));
            shape.encode(&numbers, &mut nodes, (column, 0), u16::MAX, put);
        }
        assert_eq!(bits, [0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 1]);
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_grid_without_a_number_has_no_node() {
        assert_eq!(Shape::of(0, 5).len(), 0);
        let whole = Shape::of(8192, 8192);
        assert_eq!((whole.depth, whole.levels[13].0), (14, 1));
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

        /// Asked with a bound that grows, as from layer to layer, for all numbers in each round.
        // Covers: REQ-CODEC-0008
        #[test]
        fn the_numbers_come_back_with_no_bit_too_many(
            (width, numbers) in (1_usize..12, 1_usize..12).prop_flat_map(|(width, height)| {
                (Just(width), prop::collection::vec(0_u16..9, width * height))
            }),
            bounds in prop::collection::btree_set(1_u16..11, 1..5),
        ) {
            let height = numbers.len() / width;
            let mut encoder = Encoder::new(width, height, &numbers);
            let shape = Shape::of(width.try_into().unwrap(), height.try_into().unwrap());
            let mut nodes = vec![Node::default(); shape.len() as usize];
            let mut all = numbers.clone();
            all.resize(nodes.len(), 0);
            shape.fill(&mut all);
            let mut said = nodes.clone();
            for bound in bounds {
                for (at, number) in numbers.iter().enumerate() {
                    let mut bits = Vec::new();
                    encoder.encode(at % width, at / width, bound, &mut bits);
                    let place = ((at % width).try_into().unwrap(), (at / width).try_into().unwrap());
                    let mut ours = Vec::new();
                    shape.encode(&all, &mut said, place, bound, |bit| ours.push(bit));
                    prop_assert_eq!(&ours, &bits, "the encoder of the library");
                    let mut bits = bits.into_iter();
                    let found = shape.decode(&mut nodes, place, bound, || bits.next().ok_or(()));
                    prop_assert_eq!(found, Ok(Some(*number).filter(|number| *number < bound)));
                    prop_assert_eq!(bits.next(), None);
                }
            }
        }
    }
}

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
            for bound in bounds {
                for (at, number) in numbers.iter().enumerate() {
                    let mut bits = Vec::new();
                    encoder.encode(at % width, at / width, bound, &mut bits);
                    let mut bits = bits.into_iter();
                    let place = ((at % width).try_into().unwrap(), (at / width).try_into().unwrap());
                    let found = shape.decode(&mut nodes, place, bound, || bits.next().ok_or(()));
                    prop_assert_eq!(found, Ok(Some(*number).filter(|number| *number < bound)));
                    prop_assert_eq!(bits.next(), None);
                }
            }
        }
    }
}

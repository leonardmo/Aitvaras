//! The sound in pieces, cut where the user pauses. The model hears one piece
//! at a time: in a long one it drops whole sentences where the language
//! changes, and its memory grows with the length.

use std::io::{self, Read};
use std::ops::Range;

use crate::SAMPLE_RATE;

const SECOND: usize = SAMPLE_RATE as usize;
const SHORTEST: usize = 12 * SECOND;
const LONGEST: usize = 25 * SECOND;
/// How long a pause is looked for, and in which steps.
const PAUSE: usize = SECOND / 5;
const STEP: usize = SECOND / 40;

pub(crate) struct Pieces<R> {
    sound: R,
    /// Read, but not given out yet.
    ahead: Vec<i16>,
    ended: bool,
}

impl<R: Read> Pieces<R> {
    pub fn new(sound: R) -> Self {
        Pieces {
            sound,
            ahead: Vec::new(),
            ended: false,
        }
    }

    /// The next piece as it was recorded; `None` at the end. A sample cut in
    /// half at the end is left out.
    pub fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        // Enough to see that this isn't the last piece, and that what is
        // left after it isn't just a syllable.
        let wanted = LONGEST + SECOND;
        if self.ahead.len() < wanted && !self.ended {
            let more = (wanted - self.ahead.len()) * 2;
            let mut bytes = Vec::with_capacity(more);
            (&mut self.sound)
                .take(more as u64)
                .read_to_end(&mut bytes)?;
            self.ended = bytes.len() < more;
            let (samples, _) = bytes.as_chunks::<2>();
            self.ahead
                .extend(samples.iter().map(|&two| i16::from_le_bytes(two)));
        }
        if self.ahead.is_empty() {
            return Ok(None);
        }
        let cut = if self.ahead.len() < wanted {
            self.ahead.len()
        } else {
            quietest(&self.ahead, SHORTEST..LONGEST)
        };
        Ok(Some(
            self.ahead.drain(..cut).flat_map(i16::to_le_bytes).collect(),
        ))
    }
}

/// The middle of the quietest moment in `range`.
fn quietest(samples: &[i16], range: Range<usize>) -> usize {
    let loud = |start: usize| -> u64 {
        samples[start..start + PAUSE]
            .iter()
            .map(|&sample| u64::from(sample.unsigned_abs()))
            .sum()
    };
    (range.start..range.end - PAUSE)
        .step_by(STEP)
        .min_by_key(|&start| loud(start))
        .map_or(range.end, |start| start + PAUSE / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(samples: &[i16]) -> Vec<Vec<u8>> {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut pieces = Pieces::new(bytes.as_slice());
        std::iter::from_fn(|| pieces.next().unwrap()).collect()
    }

    #[test]
    fn a_long_recording_is_cut_where_it_is_quiet_and_nothing_is_lost() {
        // Noise that never repeats, with a pause at 17 s.
        let mut samples: Vec<i16> = (0..70 * SECOND)
            .map(|i| 4000 + (i * 7919 % 2001) as i16)
            .collect();
        samples[17 * SECOND..17 * SECOND + PAUSE].fill(3);
        let pieces = cut(&samples);
        let all: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(pieces.concat(), all);
        let first = pieces[0].len() / 2;
        assert!(
            (17 * SECOND..17 * SECOND + PAUSE).contains(&first),
            "{first}"
        );
        for piece in &pieces[..pieces.len() - 1] {
            assert!((SHORTEST..=LONGEST).contains(&(piece.len() / 2)));
        }
    }

    #[test]
    fn a_short_one_stays_whole() {
        assert_eq!(cut(&vec![5; 25 * SECOND]).len(), 1);
        assert_eq!(cut(&[1]), [vec![1, 0]]);
        assert!(cut(&[]).is_empty());
        // Half a sample at the end.
        assert_eq!(
            Pieces::new([1, 0, 9].as_slice()).next().unwrap(),
            Some(vec![1, 0])
        );
        assert_eq!(Pieces::new([9].as_slice()).next().unwrap(), None);
    }

    /// What is left after a cut is worth hearing.
    #[test]
    fn the_last_piece_is_never_a_syllable() {
        for more in [1, SECOND / 2, SECOND, 2 * SECOND] {
            let pieces = cut(&vec![5; LONGEST + more]);
            assert!(pieces.last().unwrap().len() / 2 >= SECOND);
        }
    }
}

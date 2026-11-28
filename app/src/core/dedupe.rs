//! Near-duplicate clustering over embedding vectors.

use crate::core::domain::MessageId;

/// A group of near-duplicate messages represented by its first (oldest) member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    pub representative: MessageId,
    /// Other members (excluding the representative), in input order.
    pub duplicates: Vec<MessageId>,
}

/// Cosine similarity. Returns 0.0 for mismatched lengths or zero vectors.
#[must_use]
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// Greedy single-pass clustering: each item joins the first cluster whose
/// representative is at least `threshold` similar, otherwise starts a new one.
///
/// `items` must be in chronological order so the oldest message is the representative.
#[must_use]
pub fn cluster(items: &[(MessageId, Vec<f32>)], threshold: f32) -> Vec<Cluster> {
    let mut clusters: Vec<(usize, Cluster)> = Vec::new();
    for (idx, (id, v)) in items.iter().enumerate() {
        if let Some((_, c)) = clusters
            .iter_mut()
            .find(|(rep_idx, _)| cosine(&items[*rep_idx].1, v) >= threshold)
        {
            c.duplicates.push(*id);
        } else {
            clusters.push((
                idx,
                Cluster {
                    representative: *id,
                    duplicates: Vec::new(),
                },
            ));
        }
    }
    clusters.into_iter().map(|(_, c)| c).collect()
}

/// Every message is its own cluster (used when embeddings are unavailable).
#[must_use]
pub fn singletons(ids: &[MessageId]) -> Vec<Cluster> {
    ids.iter()
        .map(|id| Cluster {
            representative: *id,
            duplicates: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_basics() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!((cosine(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0], &[1.0, 2.0]).abs() < f32::EPSILON);
        assert!(cosine(&[], &[]).abs() < f32::EPSILON);
        assert!(cosine(&[0.0, 0.0], &[1.0, 0.0]).abs() < f32::EPSILON);
    }

    #[test]
    fn clusters_near_duplicates_with_oldest_as_representative() {
        let items = vec![
            (MessageId(1), vec![1.0, 0.0, 0.0]),
            (MessageId(2), vec![0.0, 1.0, 0.0]),
            (MessageId(3), vec![0.99, 0.05, 0.0]),
            (MessageId(4), vec![0.0, 0.0, 1.0]),
            (MessageId(5), vec![0.98, 0.0, 0.1]),
        ];
        let c = cluster(&items, 0.95);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].representative, MessageId(1));
        assert_eq!(c[0].duplicates, vec![MessageId(3), MessageId(5)]);
        assert_eq!(c[1].representative, MessageId(2));
        assert!(c[1].duplicates.is_empty());
        assert_eq!(c[2].representative, MessageId(4));
    }

    #[test]
    fn empty_and_singletons() {
        assert!(cluster(&[], 0.9).is_empty());
        let s = singletons(&[MessageId(7), MessageId(8)]);
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|c| c.duplicates.is_empty()));
    }
}

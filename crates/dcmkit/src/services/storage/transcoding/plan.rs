//! Which presentation contexts are proposed, and which instance goes on which association.

use std::collections::HashMap;

use crate::core::Uid;
use crate::net::negotiation::ProposedContext;

use super::Transcoding;
use crate::services::storage::Instance;
use crate::services::storage::scu::{Batch, MAX_CONTEXTS};

/// The transfer syntaxes to propose for a SOP Class.
struct Group {
    sop_class: Uid,
    transfer_syntaxes: Vec<Uid>,
}

/// The associations that send `instances` with `transcoding`: for each SOP Class, in the order first
/// met, a context for each transfer syntax its instances are stored in, in the order first met, and
/// for each of `transcoding`. The contexts of a SOP Class are together, but for one that has more than
/// an association can: each of its associations has some of the transfer syntaxes the instances are
/// stored in, and those of `transcoding`.
pub(in crate::services::storage) fn plan(
    instances: &[Instance],
    transcoding: &Transcoding,
) -> Vec<Batch> {
    // One context is left for the transfer syntax of an instance.
    let targets: Vec<Uid> = transcoding.uids().take(MAX_CONTEXTS - 1).collect();

    // The transfer syntaxes each SOP Class is stored in.
    let mut stored: Vec<Group> = Vec::new();
    let mut positions: HashMap<Uid, usize> = HashMap::new();
    let mut met = std::collections::HashSet::new();
    for instance in instances {
        let (sop_class, transfer_syntax) = (instance.sop_class(), instance.transfer_syntax());
        if !met.insert((sop_class, transfer_syntax)) {
            continue;
        }
        let position = *positions.entry(sop_class).or_insert_with(|| {
            stored.push(Group {
                sop_class,
                transfer_syntaxes: Vec::new(),
            });
            stored.len() - 1
        });
        if let Some(group) = stored.get_mut(position) {
            group.transfer_syntaxes.push(transfer_syntax);
        }
    }

    let mut associations: Vec<Vec<(Uid, [Uid; 1])>> = Vec::new();
    let mut batch_of: HashMap<(Uid, Uid), usize> = HashMap::new();
    for group in stored.into_iter().flat_map(|group| split(group, &targets)) {
        let fits = associations
            .last()
            .is_some_and(|last| last.len() + group.transfer_syntaxes.len() <= MAX_CONTEXTS);
        if !fits {
            associations.push(Vec::new());
        }
        let batch = associations.len() - 1;
        if let Some(contexts) = associations.last_mut() {
            for transfer_syntax in group.transfer_syntaxes {
                contexts.push((group.sop_class, [transfer_syntax]));
                batch_of
                    .entry((group.sop_class, transfer_syntax))
                    .or_insert(batch);
            }
        }
    }

    let mut batches: Vec<Batch> = associations
        .into_iter()
        .map(|contexts| Batch {
            // At most as many as one association has, so all are in the first batch.
            contexts: ProposedContext::batched(contexts)
                .into_iter()
                .next()
                .unwrap_or_default(),
            instances: Vec::new(),
        })
        .collect();
    for (index, instance) in instances.iter().enumerate() {
        let pair = (instance.sop_class(), instance.transfer_syntax());
        if let Some(batch) = batch_of.get(&pair).and_then(|at| batches.get_mut(*at)) {
            batch.instances.push(index);
        }
    }
    batches
}

/// `group` with `targets`, in as few parts of at most [`MAX_CONTEXTS`] transfer syntaxes as it takes,
/// each with all of `targets`, which are fewer than that.
fn split(group: Group, targets: &[Uid]) -> Vec<Group> {
    let Group {
        sop_class,
        transfer_syntaxes: stored,
    } = group;
    let others = targets.iter().filter(|target| !stored.contains(target));
    if stored.len() + others.clone().count() <= MAX_CONTEXTS {
        let transfer_syntaxes = stored.iter().chain(others).copied().collect();
        return vec![Group {
            sop_class,
            transfer_syntaxes,
        }];
    }
    let own: Vec<Uid> = stored
        .into_iter()
        .filter(|syntax| !targets.contains(syntax))
        .collect();
    own.chunks(MAX_CONTEXTS - targets.len())
        .map(|own| Group {
            sop_class,
            transfer_syntaxes: own.iter().chain(targets).copied().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::LazyLock;

    use proptest::prelude::*;

    use super::*;
    use crate::codecs::{
        CodecError, CodecRegistry, Encoded, Encoder, PixelDescription, Transcoder,
    };
    use crate::dictionary::uids;
    use crate::encoding::{EncapsulatedSyntax, TransferSyntax};
    use crate::services::storage::TranscodingError;

    /// A made-up UID, numbered `n`.
    fn made_up(n: usize) -> Uid {
        Uid::new(&format!("1.2.826.0.1.3680043.9.9999.801.{n}")).expect("a UID")
    }

    fn instance((sop_class, transfer_syntax): (Uid, Uid)) -> Instance {
        Instance::from_encoded(sop_class, made_up(0), transfer_syntax, vec![0; 2]).expect("even")
    }

    // Covers: REQ-SVC-0008
    #[test]
    fn a_malformed_uid_is_refused() {
        // Only this crate can make one, and only with the constructor meant for tests.
        let malformed = TransferSyntax::Encapsulated(EncapsulatedSyntax::new("1..2"));
        let error = Transcoding::new(Transcoder::default(), [malformed]).unwrap_err();
        assert!(matches!(
            error,
            TranscodingError::InvalidUid { uid: "1..2", .. }
        ));
    }

    fn transcoding() -> Transcoding {
        let targets = [
            TransferSyntax::RLE_LOSSLESS,
            TransferSyntax::ExplicitVrLittleEndian,
            // Counts once.
            TransferSyntax::RLE_LOSSLESS,
        ];
        Transcoding::new(Transcoder::default(), targets).expect("encoders")
    }

    /// The pairs of the contexts of each association.
    fn pairs(batches: &[Batch]) -> Vec<Vec<(Uid, Uid)>> {
        let uid = |name: &crate::net::negotiation::Name| name.uid().expect("a UID");
        batches
            .iter()
            .map(|batch| {
                let contexts = batch.contexts.iter().map(|context| {
                    let [transfer_syntax] = &context.transfer_syntaxes[..] else {
                        panic!("one transfer syntax for each context");
                    };
                    (uid(&context.abstract_syntax), uid(transfer_syntax))
                });
                contexts.collect()
            })
            .collect()
    }

    // Covers: REQ-SVC-0008
    #[test]
    fn a_context_for_each_transfer_syntax_stored_and_each_of_the_option() {
        let [rle, explicit] = [uids::RLE_LOSSLESS, uids::EXPLICIT_VR_LITTLE_ENDIAN]
            .map(|uid| Uid::new(uid).expect("a UID"));
        let (ct, mr) = (made_up(1), made_up(2));
        let own = made_up(3);
        let instances = [(ct, own), (mr, explicit), (ct, explicit), (ct, own)].map(instance);
        let batches = plan(&instances, &transcoding());
        assert_eq!(
            pairs(&batches),
            [[
                (ct, own),
                (ct, explicit),
                (ct, rle),
                (mr, explicit),
                (mr, rle)
            ]]
        );
        assert_eq!(batches[0].instances, [0, 1, 2, 3]);
        assert!(plan(&[], &transcoding()).is_empty());
    }

    // Covers: REQ-SVC-0008
    #[test]
    fn the_contexts_of_a_sop_class_are_on_one_association() {
        // Three for each: 42 SOP Classes make 126, and the next opens another association.
        let instances: Vec<_> = (0..43)
            .map(|n| instance((made_up(n), made_up(1000))))
            .collect();
        let sizes: Vec<_> = plan(&instances, &transcoding())
            .iter()
            .map(|batch| (batch.contexts.len(), batch.instances.len()))
            .collect();
        assert_eq!(sizes, [(126, 42), (3, 1)]);
    }

    /// An encoder that is only there: nothing is encoded here.
    #[derive(Debug)]
    struct Unused;

    impl Encoder for Unused {
        fn encode(&self, _: &[u8], _: &PixelDescription) -> Result<Encoded, CodecError> {
            unreachable!("nothing is encoded")
        }

        fn is_lossy(&self) -> bool {
            false
        }
    }

    // Covers: REQ-SVC-0008
    #[test]
    fn of_more_than_127_transfer_syntaxes_the_first_127_are_proposed() {
        // `EncapsulatedSyntax` has a `&'static str`; what a static holds is no leak for Miri.
        static TARGETS: LazyLock<Vec<Uid>> =
            LazyLock::new(|| (0..130).map(|n| made_up(5000 + n)).collect());
        let targets: Vec<&'static str> = TARGETS.iter().map(Uid::as_str).collect();
        let codecs = targets.iter().fold(CodecRegistry::new(), |codecs, uid| {
            codecs.with_encoder(uid, Unused)
        });
        let syntaxes = targets
            .iter()
            .map(|&uid| TransferSyntax::Encapsulated(EncapsulatedSyntax::new(uid)));
        let transcoding = Transcoding::new(Transcoder::new(codecs), syntaxes).expect("encoders");
        // Two own transfer syntaxes of a SOP Class, one of them the last of the option, which counts as
        // no other does then; and another SOP Class.
        let (class, other) = (made_up(1), made_up(2));
        let instances = [
            (class, made_up(3)),
            (class, made_up(5129)),
            (other, made_up(3)),
        ]
        .map(instance);
        let batches = plan(&instances, &transcoding);
        assert_eq!(batches.len(), 3);
        for (index, (batch, contexts)) in batches.iter().zip(pairs(&batches)).enumerate() {
            assert_eq!(batch.instances, [index]);
            let (class, own) = (
                instances[index].sop_class(),
                instances[index].transfer_syntax(),
            );
            let first = (0..127).map(|n| (class, made_up(5000 + n)));
            assert!(
                contexts
                    .into_iter()
                    .eq(std::iter::once((class, own)).chain(first))
            );
        }
    }

    proptest! {
        // Covers: REQ-SVC-0008
        /// Whatever is stored: no association is over the maximum, each instance is on one, which
        /// proposes its transfer syntax and those of the option for its SOP Class, and nothing is proposed
        /// twice on one association.
        #[test]
        fn each_instance_goes_where_all_it_needs_is_proposed(
            stored in proptest::collection::vec((0..4_usize, 0..200_usize), 0..400),
        ) {
            let transcoding = transcoding();
            let targets: Vec<Uid> = transcoding.uids().collect();
            let stored: Vec<(Uid, Uid)> = stored
                .into_iter()
                .map(|(class, syntax)| {
                    // Some are stored in a transfer syntax of the option.
                    let syntax = targets.get(syntax).copied().unwrap_or(made_up(1000 + syntax));
                    (made_up(class), syntax)
                })
                .collect();
            let instances: Vec<Instance> = stored.iter().copied().map(instance).collect();
            let batches = plan(&instances, &transcoding);
            let mut sent = Vec::new();
            for (batch, contexts) in batches.iter().zip(pairs(&batches)) {
                prop_assert!((1..=MAX_CONTEXTS).contains(&contexts.len()));
                prop_assert!(batch.instances.is_sorted());
                let proposed: HashSet<(Uid, Uid)> = contexts.iter().copied().collect();
                prop_assert_eq!(proposed.len(), contexts.len());
                for &index in &batch.instances {
                    let (class, own) = stored[index];
                    prop_assert!(proposed.contains(&(class, own)));
                    prop_assert!(targets.iter().all(|&to| proposed.contains(&(class, to))));
                    sent.push(index);
                }
            }
            sent.sort_unstable();
            prop_assert!(sent.into_iter().eq(0..stored.len()));
        }
    }
}

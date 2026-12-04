//! The format-neutral salvage adapter trait and its evidence types.
//!
//! The trait carries the six common salvage verbs of the driver convention
//! (`docs/three-layers.md`):
//!
//! | Verb | Method |
//! |---|---|
//! | Find candidates | [`SalvageAdapter::find_candidates`] |
//! | Walk chains or extents | [`SalvageAdapter::walk_extents`] |
//! | Rebuild the tree | [`SalvageAdapter::rebuild_tree`] |
//! | Report damage | [`SalvageAdapter::report_damage`] |
//! | Read by extent | [`SalvageAdapter::read_extent`] |
//! | Materialize from a plan | [`SalvageAdapter::materialize`], or [`SalvageAdapter::plan_reader`] for positioned reads |
//!
//! [`SalvageAdapter::capabilities`] says which of them, and which
//! deletion-specific parts, a driver lacks.
//!
//! # Read-only by type
//!
//! Every method that touches the source takes it as `&dyn BlockRead`, a
//! positioned-read trait with no write path. No method takes a device that can
//! be written, a path, or a handle that could become one. A runtime flag is not
//! the guarantee; the parameter type is.
//!
//! Materialization writes only to a caller-supplied [`io::Write`] sink. No
//! device type in rust-fs-core implements `io::Write`, so a source device
//! cannot be passed as the sink, and the borrow rules refuse one value as both
//! `source` and `sink`. A second handle to the same file cannot be detected by
//! type, so callers must not direct output at the source's own path.
//!
//! # Evidence, not trusted files
//!
//! Results are plain serializable data without handles: [`Candidate`],
//! [`ExtentWalk`], [`Tree`], [`Damage`], [`Plan`] and the reports. Damaged
//! records are returned with their damage flagged, never dropped for it.
//! Large results stream to a caller-provided [`Sink`]. An empty successful
//! result always means nothing was found; a missing capability is reported as
//! [`SalvageError::Unsupported`] naming the [`Feature`].
//!
//! # Vocabulary across drivers
//!
//! For a filesystem, a candidate is a directory record, inode or similar
//! object description, and the tree is the directory hierarchy. For a block
//! device container (qcow2, vhd, vhdx, vmdk), a candidate is a header, table
//! entry or footer that may be valid, the tree is the mapping from virtual
//! offsets to physical ones, and a plan rebuilds the virtual disk from
//! surviving extents. Extents are always byte ranges on the source the adapter
//! was given.
//!
//! # Read-only formats
//!
//! An inherently read-only format, such as squashfs or erofs, lists
//! [`Feature::DeletedCandidates`] and [`Feature::DeletedExtents`] as missing.
//! Its scans then return extant and damaged candidates only, and
//! [`SalvageAdapter::walk_extents`] refuses a deleted candidate with
//! `Unsupported`. The absence is visible in the flags, never implied by an
//! empty scan.
//!
//! # Origin
//!
//! The trait and its types were defined in rust-fs-exfat and moved here
//! unchanged in shape, so every driver shares one definition. A driver's
//! [`PrimitiveAPI`](super::PrimitiveAPI) binds these verbs to its own source.

use crate::BlockRead;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::ops::ControlFlow;

mod plan;

use plan::Resolved;
pub use plan::{
    ClusterLayout, Plan, PlanCheck, PlanFault, PlanMetadata, PlanOverlap, PlanRead, PlanReader,
    PlanStep,
};

/// Bytes [`SalvageAdapter::materialize`] copies per source read.
const MATERIALIZE_CHUNK: u64 = 64 * 1024;

/// A byte range on the source device.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub struct Extent {
    pub offset: u64,
    pub length: u64,
}

impl Extent {
    pub const fn new(offset: u64, length: u64) -> Self {
        Self { offset, length }
    }

    /// The first byte past the range, or `None` when it is not representable.
    pub fn end(&self) -> Option<u64> {
        self.offset.checked_add(self.length)
    }
}

/// A salvage operation or deletion-specific part that a driver may lack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Feature {
    FindCandidates,
    WalkExtents,
    RebuildTree,
    ReportDamage,
    ReadExtent,
    Materialize,
    /// Finding candidates that the format records as deleted.
    DeletedCandidates,
    /// Following the storage claims of deleted candidates.
    DeletedExtents,
    /// Materializing plan steps that name clusters, through
    /// [`SalvageAdapter::cluster_layout`].
    ClusterSteps,
    /// Decoding walk extents whose source bytes are encoded, through
    /// [`SalvageAdapter::read_encoded`].
    EncodedExtents,
    /// Building an adapter from a caller's geometry hypothesis, through
    /// [`PrimitiveAPI::adapter_with`](super::PrimitiveAPI::adapter_with).
    GeometryHypotheses,
}

impl Feature {
    /// A stable name for messages and serialized capability lists.
    pub const fn name(self) -> &'static str {
        match self {
            Self::FindCandidates => "find-candidates",
            Self::WalkExtents => "walk-extents",
            Self::RebuildTree => "rebuild-tree",
            Self::ReportDamage => "report-damage",
            Self::ReadExtent => "read-extent",
            Self::Materialize => "materialize",
            Self::DeletedCandidates => "deleted-candidates",
            Self::DeletedExtents => "deleted-extents",
            Self::ClusterSteps => "cluster-steps",
            Self::EncodedExtents => "encoded-extents",
            Self::GeometryHypotheses => "geometry-hypotheses",
        }
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// What a driver lacks. Flags name absences, so an empty list means the
/// adapter supports every [`Feature`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub missing: Vec<Feature>,
}

impl Capabilities {
    pub fn supports(&self, feature: Feature) -> bool {
        !self.missing.contains(&feature)
    }

    /// `Ok` when supported, otherwise [`SalvageError::Unsupported`] naming it.
    pub fn require(&self, feature: Feature) -> Result<(), SalvageError> {
        if self.supports(feature) {
            Ok(())
        } else {
            Err(SalvageError::Unsupported(feature))
        }
    }
}

/// Why a salvage operation could not run. Damage is never one of these: it is
/// returned as evidence. These are operational failures and refusals.
#[derive(Debug)]
#[non_exhaustive]
pub enum SalvageError {
    /// The adapter lacks this feature.
    Unsupported(Feature),
    /// No copy of the format's layout is usable, so storage claims cannot be
    /// mapped onto the source.
    NoGeometry,
    /// The request names bytes outside the source, or an unrepresentable range.
    Bounds,
    /// The source failed a read that the operation could not report as evidence.
    Device(crate::Error),
    /// The caller's output sink failed.
    Sink(io::Error),
    /// The plan cannot be executed as written. Nothing was read or written.
    Plan(PlanFault),
}

impl fmt::Display for SalvageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(feature) => {
                write!(formatter, "salvage feature unsupported: {feature}")
            }
            Self::NoGeometry => formatter.write_str("no usable layout copy on the source"),
            Self::Bounds => formatter.write_str("range outside the source or not representable"),
            Self::Device(error) => write!(formatter, "source read failed: {error}"),
            Self::Sink(error) => write!(formatter, "output sink failed: {error}"),
            Self::Plan(fault) => fault.fmt(formatter),
        }
    }
}

impl std::error::Error for SalvageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Device(error) => Some(error),
            Self::Sink(error) => Some(error),
            _ => None,
        }
    }
}

/// Receives streamed results. Returning [`ControlFlow::Break`] stops the
/// operation; its report says where, so the caller can resume.
pub trait Sink<T> {
    fn accept(&mut self, item: T) -> ControlFlow<()>;
}

impl<T> Sink<T> for Vec<T> {
    fn accept(&mut self, item: T) -> ControlFlow<()> {
        self.push(item);
        ControlFlow::Continue(())
    }
}

impl<T, F: FnMut(T) -> ControlFlow<()>> Sink<T> for F {
    fn accept(&mut self, item: T) -> ControlFlow<()> {
        self(item)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CandidateKind {
    File,
    Directory,
    /// A format structure, such as a boot sector, superblock, container header,
    /// table entry or footer.
    Structure,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CandidateState {
    Live,
    /// The format records the object as deleted.
    Deleted,
    /// The format has no deleted state for this record, or its bytes do not say.
    Unknown,
}

/// The result of the format's own check on a candidate's record bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Integrity {
    /// A checksum or equivalent check over the record passed.
    Verified,
    /// The check failed; the record is damaged evidence, not noise.
    Failed,
    /// The format has no check for this record.
    Unchecked,
}

/// A possible object found in raw bytes, never a trusted file.
///
/// [`SalvageAdapter::candidate_id`] identifies the candidate within one
/// source, and trees and callers refer to candidates by it. It is
/// `location.offset` unless the driver's records share source bytes.
/// `detail` holds the format-specific fields the driver needs to walk the
/// candidate again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate<D> {
    /// The record bytes that describe the candidate.
    pub location: Extent,
    pub kind: CandidateKind,
    pub state: CandidateState,
    pub integrity: Integrity,
    pub name: Option<String>,
    /// Logical size in bytes, as the record claims it.
    pub size: Option<u64>,
    pub detail: D,
}

/// The outcome of a candidate scan whose candidates went to a sink.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    /// Candidates passed to the sink.
    pub candidates: u64,
    /// Ranges inside the scan that could not be read. Nothing in them was
    /// decoded, and no candidate overlapping them was reported.
    pub unreadable: Vec<Extent>,
    /// Set when the sink stopped the scan: the first byte not yet scanned.
    /// When several candidates share one record and the sink stopped among
    /// them, this is the record's first byte, and a scan resumed there
    /// delivers that record's candidates again; a caller drops the ones it
    /// already has by [`SalvageAdapter::candidate_id`].
    pub stopped_at: Option<u64>,
}

/// Why an extent walk ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WalkEnd {
    /// Every claimed byte was mapped.
    Complete,
    /// The claim's map ended, or held a free, bad or reserved marker, before
    /// the claim was covered.
    Broken,
    /// The next storage unit lies outside the area the map may address.
    OutOfRange,
    /// The claim returned to a storage unit it had already used.
    Cycle,
    /// The map bytes needed to continue could not be read.
    Unreadable(Extent),
}

/// One run of a candidate's storage: the file bytes from `offset` are held
/// by the source bytes `source`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkExtent {
    /// The byte offset in the candidate's own data (the file offset).
    pub offset: u64,
    /// The source bytes the format allocated for that data.
    pub source: Extent,
    /// The format allocated the bytes but records them as not yet written
    /// (an ext4 uninitialized extent, an XFS unwritten extent): they read as
    /// zeros, whatever the source holds.
    #[serde(default, skip_serializing_if = "is_false")]
    pub uninitialized: bool,
    /// The source bytes are encoded -- compressed, as an EROFS pcluster, a
    /// SquashFS block or fragment, a Btrfs compressed extent or an NTFS LZNT1
    /// unit -- and the run's file bytes are part of what they decode to.
    /// `None` when they are stored as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoded: Option<Encoding>,
}

/// How a walk extent's source bytes are encoded, and which of the bytes they
/// decode to are the run's: `decoded[offset .. offset + length]`.
///
/// A unit of stored bytes can serve several runs: a deduplicated EROFS
/// pcluster, a SquashFS fragment block holding the tails of many files.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Encoding {
    /// The codec, in the format's own lowercase terms: `"lz4"`, `"lzma"`,
    /// `"zstd"`, `"deflate"`, `"lznt1"`, or a transform such as an EROFS
    /// interlaced block. The driver that walked the extent decodes it
    /// through [`SalvageAdapter::read_encoded`].
    pub codec: String,
    /// The bytes the stored unit decodes to in all.
    pub decoded: u64,
    /// Where the run's bytes start in the decoded bytes.
    #[serde(default)]
    pub offset: u64,
    /// The file bytes the run covers.
    pub length: u64,
}

impl Encoding {
    /// A run that is the whole of what its stored bytes decode to.
    pub fn whole(codec: &str, decoded: u64) -> Self {
        Self {
            codec: codec.to_owned(),
            decoded,
            offset: 0,
            length: decoded,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl WalkExtent {
    /// A run stored as it is: `source` holds the file bytes from `offset`.
    pub fn stored(offset: u64, source: Extent) -> Self {
        Self {
            offset,
            source,
            uninitialized: false,
            encoded: None,
        }
    }

    /// The file bytes the run covers: the decoded length when encoded,
    /// otherwise the source length.
    pub fn length(&self) -> u64 {
        self.encoded
            .as_ref()
            .map_or(self.source.length, |encoding| encoding.length)
    }

    /// The first file byte past the run, or `None` when not representable.
    pub fn end(&self) -> Option<u64> {
        self.offset.checked_add(self.length())
    }
}

/// The storage a candidate claims, as far as its map could be followed.
///
/// Extents are in file order and do not overlap in the file. A gap between
/// them, or before the first, is a hole: the format stores nothing there and
/// the bytes read as zeros (sparse files on ext4, XFS and NTFS). Adjacent
/// stored extents are merged where both the file and the source continue
/// and the `uninitialized` flags agree; encoded extents are never merged.
/// Every extent ends at or before `claimed`, in file bytes. Data stored
/// inside a record (ext4 inline data, an NTFS resident attribute) is an
/// extent over those record bytes. Compressed data is an extent with an
/// [`Encoding`]: its source is the bytes as stored, and the file bytes come
/// from [`SalvageAdapter::read_encoded`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtentWalk {
    /// File-ordered runs, trimmed to the claimed size. A broken walk keeps
    /// every extent it reached.
    pub extents: Vec<WalkExtent>,
    /// Bytes the candidate claims.
    pub claimed: u64,
    /// [`WalkEnd::Complete`] means every claimed byte is accounted for: held
    /// by an extent, uninitialized, or a hole.
    pub end: WalkEnd,
}

impl ExtentWalk {
    /// A walk whose source extents hold the file back to back from offset 0,
    /// with no holes: the shape of a FAT or exFAT cluster chain.
    pub fn contiguous(sources: Vec<Extent>, claimed: u64, end: WalkEnd) -> Self {
        let mut offset = 0u64;
        let extents = sources
            .into_iter()
            .map(|source| {
                let extent = WalkExtent::stored(offset, source);
                offset = offset.saturating_add(source.length);
                extent
            })
            .collect();
        Self {
            extents,
            claimed,
            end,
        }
    }

    /// Source bytes the walk mapped, as stored: uninitialized ones included,
    /// encoded ones at their encoded size.
    pub fn mapped(&self) -> u64 {
        self.extents.iter().map(|extent| extent.source.length).sum()
    }

    /// The source extents, in file order.
    pub fn sources(&self) -> impl Iterator<Item = Extent> + '_ {
        self.extents.iter().map(|extent| extent.source)
    }

    /// The plan that rebuilds the candidate's data from this walk: source
    /// bytes where they are stored, zeros for holes and uninitialized runs.
    /// A complete walk's plan is exactly `claimed` bytes long; an incomplete
    /// one ends at the last byte the walk reached.
    pub fn plan(&self) -> Plan {
        plan_walk(
            self.claimed,
            self.end,
            self.extents
                .iter()
                .map(|extent| (extent.offset, extent.length(), extent.plan_step())),
        )
    }
}

/// A walk run that can include an encoded unit stored in several ranges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WalkRun {
    /// A run with one source range.
    Single(WalkExtent),
    /// One encoded unit. Concatenate the source ranges in the listed order.
    EncodedRanges {
        offset: u64,
        sources: Vec<Extent>,
        encoding: Encoding,
    },
}

impl WalkRun {
    /// The file offset of the run.
    pub fn offset(&self) -> u64 {
        match self {
            Self::Single(extent) => extent.offset,
            Self::EncodedRanges { offset, .. } => *offset,
        }
    }

    /// The file bytes covered by the run.
    pub fn length(&self) -> u64 {
        match self {
            Self::Single(extent) => extent.length(),
            Self::EncodedRanges { encoding, .. } => encoding.length,
        }
    }

    /// The first file byte past the run, if representable.
    pub fn end(&self) -> Option<u64> {
        self.offset().checked_add(self.length())
    }

    /// The stored ranges in decoding order.
    pub fn sources(&self) -> &[Extent] {
        match self {
            Self::Single(extent) => std::slice::from_ref(&extent.source),
            Self::EncodedRanges { sources, .. } => sources,
        }
    }

    /// The codec and decoded slice, when this is an encoded run.
    pub fn encoding(&self) -> Option<&Encoding> {
        match self {
            Self::Single(extent) => extent.encoded.as_ref(),
            Self::EncodedRanges { encoding, .. } => Some(encoding),
        }
    }

    fn plan_step(&self) -> PlanStep {
        match self {
            Self::Single(extent) => extent.plan_step(),
            Self::EncodedRanges {
                sources, encoding, ..
            } => PlanStep::EncodedRanges {
                sources: sources.clone(),
                encoding: encoding.clone(),
            },
        }
    }
}

/// A file-ordered extent walk that can describe fragmented encoded units.
/// File offsets, holes, claimed length and the walk's end follow the same
/// rules as [ExtentWalk].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtentWalkWithRanges {
    /// Runs in file order.
    pub extents: Vec<WalkRun>,
    /// Bytes the candidate claims.
    pub claimed: u64,
    /// Why the walk ended.
    pub end: WalkEnd,
}

impl From<ExtentWalk> for ExtentWalkWithRanges {
    fn from(walk: ExtentWalk) -> Self {
        Self {
            extents: walk.extents.into_iter().map(WalkRun::Single).collect(),
            claimed: walk.claimed,
            end: walk.end,
        }
    }
}

impl ExtentWalkWithRanges {
    /// All source ranges in file order, with each encoded run in decoding order.
    pub fn sources(&self) -> impl Iterator<Item = Extent> + '_ {
        self.extents
            .iter()
            .flat_map(|run| run.sources().iter().copied())
    }

    /// Rebuild the file bytes described by the walk, including holes.
    pub fn plan(&self) -> Plan {
        plan_walk(
            self.claimed,
            self.end,
            self.extents
                .iter()
                .map(|run| (run.offset(), run.length(), run.plan_step())),
        )
    }
}

impl WalkExtent {
    fn plan_step(&self) -> PlanStep {
        match (&self.encoded, self.uninitialized) {
            (_, true) => PlanStep::Zeros(self.length()),
            (Some(encoding), false) => PlanStep::Encoded {
                source: self.source,
                encoding: encoding.clone(),
            },
            (None, false) => PlanStep::Extent(self.source),
        }
    }
}

fn plan_walk(claimed: u64, end: WalkEnd, runs: impl Iterator<Item = (u64, u64, PlanStep)>) -> Plan {
    let mut steps = Vec::new();
    let mut at = 0u64;
    for (offset, length, step) in runs {
        if offset > at {
            steps.push(PlanStep::Zeros(offset - at));
        }
        steps.push(step);
        at = offset.saturating_add(length);
    }
    if end == WalkEnd::Complete && claimed > at {
        steps.push(PlanStep::Zeros(claimed - at));
    }
    Plan::new(steps)
}

/// A claim that a candidate sits under another one, or under the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Parent {
    Root,
    /// The parent candidate's [`SalvageAdapter::candidate_id`].
    Candidate(u64),
}

/// One claim that a candidate sits under a parent, with the name and state
/// of the record that makes it.
///
/// Formats that keep names in directory entries rather than in the object
/// (ext4, XFS, Btrfs, bcachefs) give each claim its own name: a hard-linked
/// inode has one claim per link. A claim that names nothing, such as a
/// directory's own `..`, has no name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentClaim {
    pub parent: Parent,
    /// The name the claiming record gives the candidate, as bytes: as stored
    /// on a format whose names are bytes (ext4, XFS, Btrfs, EROFS), and the
    /// UTF-8 of the name on one that stores text (FAT, exFAT, NTFS), as
    /// [`DirEntry::bytes`](super::DirEntry::bytes) holds it.
    pub name: Option<Vec<u8>>,
    /// The claiming record's state: a live entry is stronger evidence than a
    /// deleted one.
    pub state: CandidateState,
}

impl ParentClaim {
    /// A claim with no name, made by a live record.
    pub fn live(parent: Parent) -> Self {
        Self {
            parent,
            name: None,
            state: CandidateState::Live,
        }
    }
}

/// One candidate's place in the rebuilt tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeNode {
    /// The candidate's [`SalvageAdapter::candidate_id`].
    pub candidate: u64,
    /// Every parent claim found. None makes an orphan. More than one is
    /// either hard links, on a format that has them, or conflicting claims;
    /// the claims' names and states are the evidence. Claims may form cycles.
    pub parents: Vec<ParentClaim>,
}

/// Relationships rebuilt from candidates, one node per candidate in input order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
}

impl Tree {
    pub fn orphans(&self) -> impl Iterator<Item = &TreeNode> {
        self.nodes.iter().filter(|node| node.parents.is_empty())
    }

    /// Nodes with more than one parent claim: conflicting claims, or hard
    /// links on a format that has them. The claims' names and states tell
    /// which.
    pub fn conflicts(&self) -> impl Iterator<Item = &TreeNode> {
        self.nodes.iter().filter(|node| node.parents.len() > 1)
    }
}

/// The shared core of damage kinds. Format specifics go in [`Damage::detail`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum DamageKind {
    /// A signature, magic number or identifying name is wrong.
    Signature,
    /// A stored checksum disagrees with the bytes it covers.
    Checksum,
    /// Copies or structures that must agree do not.
    Mismatch,
    /// A required structure is absent.
    Missing,
    /// A field holds a value the format does not allow.
    Malformed,
    /// A chain or map stops before the structure it describes is covered.
    Broken,
    /// The format itself records a fault, such as a media-failure flag.
    Recorded,
    /// The bytes could not be read.
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    /// State that may explain other damage, such as an unclean unmount.
    Notice,
    /// Damage that a redundant copy or the format's tolerance covers.
    Warning,
    /// Damage that leaves a structure unusable as stored.
    Error,
}

/// One observation of damage: the shared core of kind, location, severity and
/// source structure, plus format-specific detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Damage {
    pub kind: DamageKind,
    pub severity: Severity,
    /// The damaged bytes, or for a missing structure where it should be.
    pub location: Extent,
    /// The format structure holding the damage, in the format's own terms.
    pub structure: String,
    /// What was observed, such as stored and computed values.
    pub detail: String,
}

/// The outcome of a damage report whose findings went to a sink.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DamageReport {
    /// Findings passed to the sink.
    pub reported: u64,
    /// Set when the sink stopped the report before every check ran.
    pub stopped: bool,
}

/// Where a run of output bytes came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterializedRange {
    /// The bytes' position in the output.
    pub output: Extent,
    /// The source bytes, when one range backs the output. Fragmented encoded
    /// runs name their stored ranges in the plan.
    pub source: Option<Extent>,
    /// False when the source bytes could not be read. The output holds zeros
    /// there to keep later offsets in place; this flag, not the bytes, is the
    /// evidence.
    pub readable: bool,
    /// True when a decoder produced the output. Decoded bytes have no
    /// one-to-one mapping to source bytes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub encoded: bool,
}

/// Provenance for every output byte of a materialized plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterializeReport {
    pub length: u64,
    /// Contiguous, in output order, covering the whole output.
    pub ranges: Vec<MaterializedRange>,
}

impl MaterializeReport {
    /// The source byte that produced an output byte, if one did. Decoded
    /// bytes have none. The plan names the ranges used by the decoder.
    pub fn source_of(&self, output: u64) -> Option<u64> {
        let range = self.ranges.iter().find(|range| {
            range.output.offset <= output && range.output.end().is_some_and(|end| output < end)
        })?;
        if range.encoded {
            return None;
        }
        Some(range.source?.offset + (output - range.output.offset))
    }

    /// Output ranges whose source bytes could not be read.
    pub fn unreadable(&self) -> impl Iterator<Item = Extent> + '_ {
        self.ranges
            .iter()
            .filter(|range| !range.readable)
            .map(|range| range.output)
    }

    fn push(&mut self, range: &MaterializedRange) {
        if range.encoded {
            append_encoded(
                &mut self.ranges,
                self.length,
                range.output.length,
                range.source,
                range.readable,
            );
        } else {
            append(
                &mut self.ranges,
                self.length,
                range.output.length,
                range.source,
                range.readable,
            );
        }
        self.length += range.output.length;
    }
}

/// Appends `length` output bytes at `at` to `ranges`, joining the last range
/// when the source continues it and readability agrees.
fn append(
    ranges: &mut Vec<MaterializedRange>,
    at: u64,
    length: u64,
    source: Option<Extent>,
    readable: bool,
) {
    if length == 0 {
        return;
    }
    if let Some(last) = ranges.last_mut() {
        let joins_source = match (last.source, source) {
            (Some(previous), Some(next)) => previous.end() == Some(next.offset),
            (None, None) => true,
            _ => false,
        };
        if joins_source
            && !last.encoded
            && last.readable == readable
            && last.output.end() == Some(at)
        {
            last.output.length += length;
            if let (Some(previous), Some(next)) = (last.source.as_mut(), source) {
                previous.length += next.length;
            }
            return;
        }
    }
    ranges.push(MaterializedRange {
        output: Extent::new(at, length),
        source,
        readable,
        encoded: false,
    });
}

/// Appends `length` output bytes at `at`, decoded from the encoded source
/// bytes `source`, as a range of their own.
fn append_encoded(
    ranges: &mut Vec<MaterializedRange>,
    at: u64,
    length: u64,
    source: Option<Extent>,
    readable: bool,
) {
    if length > 0 {
        ranges.push(MaterializedRange {
            output: Extent::new(at, length),
            source,
            readable,
            encoded: true,
        });
    }
}

fn encoded_ranges_length(stored: &[Extent], size: u64) -> Result<u64, SalvageError> {
    if stored.is_empty() {
        return Err(SalvageError::Bounds);
    }
    stored.iter().try_fold(0u64, |total, range| {
        if range.length == 0 || range.end().is_none_or(|end| end > size) {
            return Err(SalvageError::Bounds);
        }
        total.checked_add(range.length).ok_or(SalvageError::Bounds)
    })
}

fn check_decoded_range(encoding: &Encoding) -> Result<(), SalvageError> {
    if encoding
        .offset
        .checked_add(encoding.length)
        .is_none_or(|end| end > encoding.decoded)
    {
        return Err(SalvageError::Bounds);
    }
    Ok(())
}

struct EncodedRangeReader<'a> {
    source: &'a dyn BlockRead,
    stored: &'a [Extent],
    length: u64,
}

impl BlockRead for EncodedRangeReader<'_> {
    fn read_at(&self, offset: u64, mut output: &mut [u8]) -> crate::Result<()> {
        let want = output.len();
        if offset
            .checked_add(want as u64)
            .is_none_or(|end| end > self.length)
        {
            return Err(crate::Error::ShortRead {
                offset,
                want,
                got: 0,
            });
        }
        let mut within = offset;
        for range in self.stored {
            if output.is_empty() {
                break;
            }
            if within >= range.length {
                within -= range.length;
                continue;
            }
            let completed = want - output.len();
            let count = (range.length - within).min(output.len() as u64) as usize;
            let (chunk, rest) = output.split_at_mut(count);
            match self.source.read_at(range.offset + within, chunk) {
                Err(crate::Error::ShortRead { got, .. }) => {
                    return Err(crate::Error::ShortRead {
                        offset,
                        want,
                        got: completed + got,
                    });
                }
                result => result?,
            }
            output = rest;
            within = 0;
        }
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.length
    }
}

/// The common salvage surface each driver implements over its primitives.
///
/// Methods take the source as `&dyn BlockRead` per call, so an adapter value
/// holds only format context, such as geometry, and never a device.
pub trait SalvageAdapter {
    /// Format-specific candidate fields, kept as plain data.
    type Detail: Clone + fmt::Debug + Serialize + DeserializeOwned;

    /// What this adapter lacks. An empty list means nothing.
    fn capabilities(&self) -> Capabilities;

    /// The candidate's identity within one source, which trees and parent
    /// claims name: unique among the candidates of a source, and the same in
    /// every scan of it. Defaults to `location.offset`, the record's first
    /// byte, which identifies a candidate when every record has source bytes
    /// of its own. A driver whose records share source bytes overrides it
    /// with an address of its own. SquashFS inodes, packed into one
    /// compressed metadata block, use their inode reference: the block's
    /// offset shifted left 16 bits, plus the offset in the decoded block.
    fn candidate_id(&self, candidate: &Candidate<Self::Detail>) -> u64 {
        candidate.location.offset
    }

    /// Streams every candidate whose record starts inside `range`, live,
    /// deleted or damaged, to `sink`. A record may extend past the range end.
    /// Unreadable bytes are listed in the report and the scan continues.
    ///
    /// Fails with [`SalvageError::Bounds`] when `range` leaves the source.
    fn find_candidates(
        &self,
        source: &dyn BlockRead,
        range: Extent,
        sink: &mut dyn Sink<Candidate<Self::Detail>>,
    ) -> Result<ScanReport, SalvageError>;

    /// Follows the storage a candidate claims, keeping every extent reached
    /// and saying why the walk ended. A break is evidence, not an error.
    fn walk_extents(
        &self,
        source: &dyn BlockRead,
        candidate: &Candidate<Self::Detail>,
    ) -> Result<ExtentWalk, SalvageError>;

    /// Walks the candidate's storage, including encoded units that span
    /// several source ranges. Defaults to promoting the single-range walk.
    fn walk_extents_with_ranges(
        &self,
        source: &dyn BlockRead,
        candidate: &Candidate<Self::Detail>,
    ) -> Result<ExtentWalkWithRanges, SalvageError> {
        self.walk_extents(source, candidate).map(Into::into)
    }

    /// Rebuilds parent claims among `candidates`, keeping orphans and
    /// conflicting parents. Returns one node per candidate, in input order.
    fn rebuild_tree(
        &self,
        source: &dyn BlockRead,
        candidates: &[Candidate<Self::Detail>],
    ) -> Result<Tree, SalvageError>;

    /// Streams observed damage in the source's own structures to `sink`.
    /// Unreadable structures are damage findings, not errors.
    fn report_damage(
        &self,
        source: &dyn BlockRead,
        sink: &mut dyn Sink<Damage>,
    ) -> Result<DamageReport, SalvageError>;

    /// Reads bytes of `extent` starting `offset` bytes into it, up to the
    /// extent's end or the output's length, and returns how many were read.
    ///
    /// Fails with [`SalvageError::Bounds`] when `offset` exceeds the extent's
    /// length or the extent leaves the source. An `offset` equal to the
    /// length reads nothing and returns `Ok(0)`.
    fn read_extent(
        &self,
        source: &dyn BlockRead,
        extent: Extent,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, SalvageError>;

    /// Reads the file bytes of an encoded walk extent: `stored` is the
    /// extent's source bytes as stored and `encoding` says how they decode
    /// and which decoded bytes are the run's. Reads from `offset` into the
    /// run -- decoded byte `encoding.offset + offset` -- up to the run's end
    /// or the output's length, and returns how many were read: `Ok(0)` at the
    /// end, [`SalvageError::Bounds`] past it or when `stored` leaves the
    /// device.
    ///
    /// Bytes that do not decode are an error, never guessed: a plan reading
    /// them writes zeros and flags the range unreadable. Defaults to
    /// `Unsupported(EncodedExtents)` for a format that stores nothing
    /// encoded.
    fn read_encoded(
        &self,
        source: &dyn BlockRead,
        stored: Extent,
        encoding: &Encoding,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, SalvageError> {
        let _ = (source, stored, encoding, offset, output);
        Err(SalvageError::Unsupported(Feature::EncodedExtents))
    }

    /// Decodes one unit whose stored ranges form a single byte stream in
    /// list order. Physical offsets may go backwards. For several ranges,
    /// the default passes the decoder a read-only view starting at byte zero
    /// whose reads can cross range boundaries. A decoder that needs physical
    /// offsets can override this method.
    fn read_encoded_ranges(
        &self,
        source: &dyn BlockRead,
        stored: &[Extent],
        encoding: &Encoding,
        offset: u64,
        output: &mut [u8],
    ) -> Result<usize, SalvageError> {
        let length = encoded_ranges_length(stored, source.size_bytes())?;
        check_decoded_range(encoding)?;
        if offset > encoding.length {
            return Err(SalvageError::Bounds);
        }
        if let [extent] = stored {
            return self.read_encoded(source, *extent, encoding, offset, output);
        }
        let joined = EncodedRangeReader {
            source,
            stored,
            length,
        };
        self.read_encoded(&joined, Extent::new(0, length), encoding, offset, output)
    }

    /// How this adapter numbers clusters on the source, for plan steps that
    /// name them. Fails with `Unsupported` when the format has no such
    /// numbering, and with [`SalvageError::NoGeometry`] when no layout copy is
    /// usable.
    fn cluster_layout(&self) -> Result<ClusterLayout, SalvageError> {
        Err(SalvageError::Unsupported(Feature::ClusterSteps))
    }

    /// Writes the plan's output to `sink`, never to the source, and reports
    /// which source bytes produced each output byte.
    ///
    /// The plan is validated against the source size before anything is read
    /// or written: cluster steps map through [`Self::cluster_layout`], and the
    /// declared lengths must agree with the steps. Bytes past the valid length
    /// are written as zeros without reading their source. A failed source read
    /// is retried in 512-byte spans; spans that still fail are written as
    /// zeros and flagged unreadable, and the rest of the plan still runs. Only
    /// a sink failure stops it part way.
    fn materialize(
        &self,
        source: &dyn BlockRead,
        plan: &Plan,
        sink: &mut dyn io::Write,
    ) -> Result<MaterializeReport, SalvageError> {
        let reader = plan_reader_for(self, source, plan)?;
        let mut report = MaterializeReport::default();
        let mut buffer = vec![0u8; MATERIALIZE_CHUNK as usize];
        let mut offset = 0;
        while offset < reader.len() {
            let count = (reader.len() - offset).min(MATERIALIZE_CHUNK) as usize;
            let read = reader.read_at(offset, &mut buffer[..count])?;
            sink.write_all(&buffer[..count])
                .map_err(SalvageError::Sink)?;
            for range in read.ranges {
                report.push(&range);
            }
            offset += count as u64;
        }
        Ok(report)
    }

    /// Executes a plan as a positioned reader over its output, so any offset
    /// can be read on demand without materializing what comes before it.
    ///
    /// The plan is validated as [`Self::materialize`] validates it, before
    /// anything is read. Each [`PlanReader::read_at`] reads only the source
    /// bytes its request covers, with the same 512-byte retries, zero fill
    /// and provenance.
    ///
    /// `where Self: Sized` keeps the trait usable as `dyn SalvageAdapter`:
    /// the reader holds the concrete adapter, so this one method is not
    /// offered through a trait object.
    fn plan_reader<'a>(
        &'a self,
        source: &'a dyn BlockRead,
        plan: &'a Plan,
    ) -> Result<PlanReader<'a, Self>, SalvageError>
    where
        Self: Sized,
    {
        plan_reader_for(self, source, plan)
    }

    /// Checks a plan against a source of `source_size` bytes without reading
    /// anything, as [`Self::materialize`] checks it first.
    ///
    /// Refuses, as materializing would, extents past the source
    /// ([`SalvageError::Bounds`]), cluster runs outside
    /// [`Self::cluster_layout`] and declared lengths that disagree with the
    /// steps ([`SalvageError::Plan`]). Otherwise returns the output and valid
    /// lengths and the source bytes more than one step reads, as findings.
    fn check_plan(&self, plan: &Plan, source_size: u64) -> Result<PlanCheck, SalvageError> {
        self.capabilities().require(Feature::Materialize)?;
        Ok(resolve(self, source_size, plan)?.check(plan))
    }
}

/// [`SalvageAdapter::plan_reader`] for any adapter, sized or not: what
/// `materialize` uses, so it stays callable through `dyn SalvageAdapter`.
fn plan_reader_for<'a, A: SalvageAdapter + ?Sized>(
    adapter: &'a A,
    source: &'a dyn BlockRead,
    plan: &'a Plan,
) -> Result<PlanReader<'a, A>, SalvageError> {
    adapter.capabilities().require(Feature::Materialize)?;
    let resolved = resolve(adapter, source.size_bytes(), plan)?;
    Ok(PlanReader::new(adapter, source, plan, resolved))
}

/// Maps a plan onto the source through the adapter's cluster layout, which
/// is asked for only when the plan names clusters.
fn resolve<A: SalvageAdapter + ?Sized>(
    adapter: &A,
    source_size: u64,
    plan: &Plan,
) -> Result<Resolved, SalvageError> {
    let layout = if plan.has_clusters() {
        adapter.capabilities().require(Feature::ClusterSteps)?;
        Some(adapter.cluster_layout()?)
    } else {
        None
    };
    plan.resolve(source_size, layout.as_ref())
}

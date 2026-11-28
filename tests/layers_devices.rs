//! A volume on two devices: the joined source, the device map, and a file
//! spanning both rebuilt from a walk's plan.

#![cfg(feature = "layers")]

#[path = "support/toyfs.rs"]
mod toyfs;

use fs_core::layers::{
    Device, DeviceExtent, DeviceMap, DeviceSpan, Extent, ExtentWalk, JoinedSource, OpenVolume,
    PrimitiveAPI, Salvage, WalkEnd,
};
use fs_core::{BlockRead, Error};
use toyfs::{big_contents, healthy, Memory, ToyVolume, BLOCK};

fn bytes(range: std::ops::Range<u8>) -> Memory {
    Memory(range.collect())
}

fn two_devices() -> JoinedSource<Memory> {
    JoinedSource::new(vec![
        Device::new("primary", bytes(0..8)),
        Device::new("device 1", bytes(100..104)),
    ])
    .unwrap()
}

#[test]
fn devices_read_as_one_source_across_their_boundaries() {
    let joined = two_devices();
    assert_eq!(joined.size_bytes(), 12);
    let mut all = [0u8; 12];
    joined.read_at(0, &mut all).unwrap();
    assert_eq!(all, [0, 1, 2, 3, 4, 5, 6, 7, 100, 101, 102, 103]);
    let mut across = [0u8; 4];
    joined.read_at(6, &mut across).unwrap();
    assert_eq!(across, [6, 7, 100, 101]);
    let mut second = [0u8; 2];
    joined.read_at(8, &mut second).unwrap();
    assert_eq!(second, [100, 101]);
    joined.read_at(12, &mut []).unwrap();
}

#[test]
fn a_read_past_the_end_transfers_nothing() {
    let joined = two_devices();
    for offset in [9, 12, u64::MAX] {
        let mut buffer = [0xaau8; 4];
        let error = joined.read_at(offset, &mut buffer).unwrap_err();
        assert!(
            matches!(
                error,
                Error::ShortRead {
                    got: 0,
                    want: 4,
                    ..
                }
            ),
            "{offset}: {error}"
        );
        assert_eq!(buffer, [0xaa; 4]);
    }
}

#[test]
fn a_declared_length_places_the_next_device_whatever_the_image_holds() {
    let joined = JoinedSource::new(vec![
        Device::declared("longer than declared", 4, bytes(0..8)),
        Device::declared("truncated", 4, bytes(20..22)),
        Device::missing("absent", 4),
        Device::declared("empty", 0, Memory(Vec::new())),
        Device::declared("last", 2, bytes(40..42)),
    ])
    .unwrap();
    assert_eq!(joined.size_bytes(), 14);
    let spans: Vec<(u64, u64, bool)> = joined
        .map()
        .devices
        .iter()
        .map(|d| (d.span.offset, d.span.length, d.present))
        .collect();
    assert_eq!(
        spans,
        [
            (0, 4, true),
            (4, 4, true),
            (8, 4, false),
            (12, 0, true),
            (12, 2, true)
        ]
    );
    let mut four = [0u8; 4];
    joined.read_at(2, &mut four).unwrap();
    assert_eq!(four, [2, 3, 20, 21]);
    let mut two = [0u8; 2];
    joined.read_at(12, &mut two).unwrap();
    assert_eq!(two, [40, 41]);
    // The bytes the truncated image lacks, and the missing device.
    assert!(joined.read_at(6, &mut two).is_err());
    let missing = joined.read_at(8, &mut two).unwrap_err();
    assert!(missing.to_string().contains("\"absent\""), "{missing}");
    assert!(joined.read_at(11, &mut two).is_err());
}

#[test]
fn no_devices_and_unrepresentable_lengths_are_refused() {
    assert!(JoinedSource::<Memory>::new(Vec::new()).is_err());
    assert!(JoinedSource::new(vec![
        Device::<Memory>::missing("a", u64::MAX),
        Device::missing("b", 1),
    ])
    .is_err());
}

#[test]
fn boxed_sources_of_different_types_join() {
    let first: Box<dyn BlockRead> = Box::new(bytes(0..4));
    let second: Box<dyn BlockRead> = Box::new(two_devices());
    let joined: JoinedSource =
        JoinedSource::new(vec![Device::new("a", first), Device::new("b", second)]).unwrap();
    let mut across = [0u8; 2];
    joined.read_at(3, &mut across).unwrap();
    assert_eq!(across, [3, 0]);
    assert!(format!("{joined:?}").contains("JoinedSource"));
}

#[test]
fn the_map_translates_both_ways() {
    let map = two_devices().map().clone();
    assert_eq!(map.joined(1, Extent::new(1, 3)), Some(Extent::new(9, 3)));
    assert_eq!(map.joined(0, Extent::new(0, 8)), Some(Extent::new(0, 8)));
    assert_eq!(map.joined(1, Extent::new(2, 3)), None);
    assert_eq!(map.joined(2, Extent::new(0, 1)), None);
    assert_eq!(map.joined(0, Extent::new(u64::MAX, 2)), None);

    let on = |device, offset, length| DeviceExtent {
        device,
        extent: Extent::new(offset, length),
    };
    assert_eq!(map.locate(Extent::new(9, 3)), Some(vec![on(1, 1, 3)]));
    assert_eq!(
        map.locate(Extent::new(6, 4)),
        Some(vec![on(0, 6, 2), on(1, 0, 2)])
    );
    assert_eq!(map.locate(Extent::new(3, 0)), Some(Vec::new()));
    assert_eq!(map.locate(Extent::new(10, 3)), None);
    assert_eq!(map.locate(Extent::new(12, 1)), None);
    assert_eq!(map.locate(Extent::new(u64::MAX, 2)), None);

    let json = serde_json::to_string(&map).unwrap();
    assert_eq!(serde_json::from_str::<DeviceMap>(&json).unwrap(), map);
    assert_eq!(
        DeviceMap::single("primary", 5).devices,
        [DeviceSpan::new("primary", Extent::new(0, 5), true)]
    );
}

#[test]
fn a_single_device_volume_maps_its_whole_source() {
    let volume = ToyVolume::open(Memory(healthy())).unwrap();
    let size = volume.source().size_bytes();
    assert_eq!(volume.devices(), DeviceMap::single("primary", size));
}

/// `big.bin` of the toy image, split in the middle of its data into two
/// devices: its walk, the devices its extents are on, and the two halves.
fn big_on_two_devices() -> (ToyVolume, ExtentWalk, Vec<u8>, Vec<u8>) {
    let volume = ToyVolume::open(Memory(healthy())).unwrap();
    let walk = {
        let salvage = volume.salvage().unwrap();
        let candidates = salvage.all_candidates().unwrap();
        let big = candidates
            .iter()
            .find(|c| c.name.as_deref() == Some("big.bin"))
            .unwrap();
        salvage.walk_extents(big).unwrap()
    };
    assert_eq!(walk.end, WalkEnd::Complete);
    let mut first = healthy();
    let second = first.split_off((walk.extents[0].source.offset + BLOCK) as usize);
    (volume, walk, first, second)
}

#[test]
fn a_file_spanning_two_devices_is_rebuilt_from_its_walk() {
    let (volume, walk, first, second) = big_on_two_devices();
    let joined = JoinedSource::new(vec![
        Device::new("primary", Memory(first)),
        Device::new("device 1", Memory(second)),
    ])
    .unwrap();
    let touched: Vec<u32> = walk
        .sources()
        .flat_map(|extent| joined.map().locate(extent).unwrap())
        .map(|piece| piece.device)
        .collect();
    assert_eq!(touched, [0, 1]);

    let salvage = Salvage::new(volume.adapter().unwrap(), &joined);
    let mut output = Vec::new();
    let report = salvage.materialize(&walk.plan(), &mut output).unwrap();
    assert_eq!(output, big_contents());
    assert_eq!(report.unreadable().count(), 0);
}

#[test]
fn a_missing_device_is_zeros_flagged_unreadable() {
    let (volume, walk, first, second) = big_on_two_devices();
    let here = BLOCK as usize;
    let joined = JoinedSource::new(vec![
        Device::new("primary", Memory(first)),
        Device::<Memory>::missing("device 1", second.len() as u64),
    ])
    .unwrap();
    let salvage = Salvage::new(volume.adapter().unwrap(), &joined);
    let mut output = Vec::new();
    let report = salvage.materialize(&walk.plan(), &mut output).unwrap();
    let expected = big_contents();
    assert_eq!(output.len(), expected.len());
    assert_eq!(output[..here], expected[..here]);
    assert!(output[here..].iter().all(|byte| *byte == 0));
    let unreadable: Vec<Extent> = report.unreadable().collect();
    assert_eq!(
        unreadable,
        [Extent::new(BLOCK, expected.len() as u64 - BLOCK)]
    );
}

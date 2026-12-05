//! A volume whose extents are on more than one device: EROFS with a device
//! table, Btrfs over several devices.
//!
//! An [`Extent`] names bytes on one source, and it stays that way. A volume
//! on several devices joins them end to end into one [`JoinedSource`], which
//! is a [`BlockRead`] like any other. Its extents, walks, plans, structures
//! and damage findings all name bytes of the joined source, so every salvage
//! verb, plan and consumer works over it unchanged. The [`DeviceMap`] says
//! which device holds each of those bytes.
//!
//! A driver joins the devices in an order its format records (the EROFS
//! device table, the Btrfs device ids), primary first, each at the length the
//! format declares for it. Offsets then do not depend on which devices are at
//! hand, so evidence stored from one opening still names the same bytes at
//! the next. An address on one device becomes an extent through
//! [`DeviceMap::joined`]; [`DeviceMap::locate`] turns an extent back.
//!
//! A device that is [missing](Device::missing), or an image shorter than the
//! length declared for it, keeps its place. Reads of the absent bytes fail,
//! so a walk still maps the extents there and materializing them writes zeros
//! flagged unreadable.

use super::salvage::Extent;
use crate::{BlockRead, Error, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

/// One device of a volume, and the bytes of the volume's source it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DeviceSpan {
    /// The device's name in the format's own terms: `"primary"`,
    /// `"device 1"`, `"devid 2"`.
    pub name: String,
    /// Where the device's bytes are in the volume's source: its byte 0 is
    /// at `span.offset`.
    pub span: Extent,
    /// False when nothing was given for the device, so no byte of it reads.
    pub present: bool,
}

impl DeviceSpan {
    pub fn new(name: impl Into<String>, span: Extent, present: bool) -> Self {
        Self {
            name: name.into(),
            span,
            present,
        }
    }
}

/// A byte range on one device of a volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceExtent {
    /// The device's position in [`DeviceMap::devices`].
    pub device: u32,
    /// The bytes, counted from the device's own start.
    pub extent: Extent,
}

/// The devices behind a volume's source, in the order their bytes appear in
/// it. Plain data, stored beside the evidence whose extents it explains.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceMap {
    pub devices: Vec<DeviceSpan>,
}

impl DeviceMap {
    /// The map of a volume on one device of `length` bytes.
    pub fn single(name: impl Into<String>, length: u64) -> Self {
        Self {
            devices: vec![DeviceSpan::new(name, Extent::new(0, length), true)],
        }
    }

    /// The extent of the volume's source holding `extent` of the device at
    /// position `device`, counted from that device's start. `None` when there
    /// is no such device or the range leaves it.
    pub fn joined(&self, device: u32, extent: Extent) -> Option<Extent> {
        let span = self.devices.get(usize::try_from(device).ok()?)?.span;
        if extent.end()? > span.length {
            return None;
        }
        Some(Extent::new(
            span.offset.checked_add(extent.offset)?,
            extent.length,
        ))
    }

    /// The device ranges holding `extent` of the volume's source, in source
    /// order: one for each device it touches, since a run merged across two
    /// neighbouring devices is on both. `None` when any of its bytes is on no
    /// device. An empty extent touches none.
    pub fn locate(&self, extent: Extent) -> Option<Vec<DeviceExtent>> {
        let end = extent.end()?;
        let mut pieces = Vec::new();
        let mut at = extent.offset;
        for (index, device) in self.devices.iter().enumerate() {
            let span = device.span;
            let span_end = span.end()?;
            if at >= end || at < span.offset || at >= span_end {
                continue;
            }
            let length = end.min(span_end) - at;
            pieces.push(DeviceExtent {
                device: u32::try_from(index).ok()?,
                extent: Extent::new(at - span.offset, length),
            });
            at += length;
        }
        (at >= end).then_some(pieces)
    }
}

/// One device to join into a [`JoinedSource`].
pub struct Device<S = Box<dyn BlockRead>> {
    name: String,
    length: u64,
    source: Option<S>,
}

impl<S: BlockRead> Device<S> {
    /// A device whose length is its source's, for a format that records none.
    /// Prefer [`Self::declared`]: with this, a truncated image moves every
    /// device joined after it.
    pub fn new(name: impl Into<String>, source: S) -> Self {
        let length = source.size_bytes();
        Self::declared(name, length, source)
    }

    /// A device of the `length` the format declares, read from `source`.
    /// Bytes of a longer source past `length` are not part of the volume;
    /// bytes a shorter one lacks fail to read.
    pub fn declared(name: impl Into<String>, length: u64, source: S) -> Self {
        Self {
            name: name.into(),
            length,
            source: Some(source),
        }
    }

    /// A device the format declares and nobody has.
    pub fn missing(name: impl Into<String>, length: u64) -> Self {
        Self {
            name: name.into(),
            length,
            source: None,
        }
    }
}

/// Several devices read as one source, back to back in the order given.
///
/// Read-only by type, as every source of the layers is: each device is a
/// [`BlockRead`], and so is the whole.
pub struct JoinedSource<S = Box<dyn BlockRead>> {
    map: DeviceMap,
    sources: Vec<Option<S>>,
    size: u64,
}

impl<S: BlockRead> JoinedSource<S> {
    /// Joins `devices`, the first at offset 0. Refuses an empty list, and
    /// lengths whose sum is not representable.
    pub fn new(devices: Vec<Device<S>>) -> Result<Self> {
        if devices.is_empty() {
            return Err(Error::Custom("a volume has at least one device".to_owned()));
        }
        let mut map = DeviceMap::default();
        let mut sources = Vec::with_capacity(devices.len());
        let mut size = 0u64;
        for device in devices {
            let span = Extent::new(size, device.length);
            size = span.end().ok_or_else(|| {
                Error::Custom(format!(
                    "device {:?} of {} bytes ends past the largest offset",
                    device.name, device.length
                ))
            })?;
            map.devices
                .push(DeviceSpan::new(device.name, span, device.source.is_some()));
            sources.push(device.source);
        }
        Ok(Self { map, sources, size })
    }

    /// Which device holds each byte of this source.
    pub fn map(&self) -> &DeviceMap {
        &self.map
    }
}

impl<S: BlockRead> BlockRead for JoinedSource<S> {
    /// Reads across device boundaries, each part from its own device. A read
    /// past the end is refused before any transfer; a device's own error is
    /// returned as it is, with offsets counted on that device.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let want = buf.len();
        if offset
            .checked_add(want as u64)
            .is_none_or(|end| end > self.size)
        {
            return Err(Error::ShortRead {
                offset,
                want,
                got: 0,
            });
        }
        let mut at = offset;
        let mut rest = buf;
        let first = self
            .map
            .devices
            .partition_point(|device| device.span.offset + device.span.length <= at);
        let devices = self.map.devices.iter().zip(&self.sources).skip(first);
        for (device, source) in devices {
            if rest.is_empty() {
                break;
            }
            let within = at - device.span.offset;
            let count = (device.span.length - within).min(rest.len() as u64) as usize;
            if count == 0 {
                continue;
            }
            let (part, after) = std::mem::take(&mut rest).split_at_mut(count);
            match source {
                Some(source) => source.read_at(within, part)?,
                None => {
                    return Err(Error::Custom(format!(
                        "device {:?} is missing: its byte {within} cannot be read",
                        device.name
                    )))
                }
            }
            rest = after;
            at += count as u64;
        }
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.size
    }
}

impl<S> fmt::Debug for JoinedSource<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JoinedSource")
            .field("map", &self.map)
            .finish_non_exhaustive()
    }
}

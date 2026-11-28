### Added

- **A volume's extents can be on more than one device.** `layers::JoinedSource`
  reads several devices as one source, a missing or short one included, and
  `layers::DeviceMap`, returned by the new defaulted `PrimitiveAPI::devices`,
  says which device holds each byte. Conformance checks that the map covers the
  source (`primitive.devices-cover-source`).

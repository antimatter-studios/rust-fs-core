### Fixed

- **An unrelated Windows volume that answers gone no longer stops a transfer.** The mount check asks the read-only flag only of volumes that can change the target's decision; a volume outside the target or its attached drives that answers 433 while still listed is no longer asked, while a relevant volume that stays listed and gone still fails closed with its query, code, count and timing.

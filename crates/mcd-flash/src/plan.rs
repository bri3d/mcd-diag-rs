//! A flash session reduced to the ordered steps an executor performs.

use crate::alfid::Alfids;
use crate::container::{BlockType, FlashContainer, Ident, IdentDesc};
use crate::error::FlashError;
use crate::version::SpecVersion;

type Result<T> = std::result::Result<T, FlashError>;

/// What one step does to the ECU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// Download a flash driver.
    Driver,
    /// Erase only.
    Erase,
    /// Download only; a preceding [`StepKind::Erase`] step cleared the block.
    Download,
    /// Erase then download in one step.
    EraseAndDownload,
}

impl StepKind {
    pub fn erases(self) -> bool {
        matches!(self, Self::Erase | Self::EraseAndDownload)
    }

    pub fn downloads(self) -> bool {
        matches!(self, Self::Driver | Self::Download | Self::EraseAndDownload)
    }
}

/// One block's step.
#[derive(Debug, Clone)]
pub struct FlashStep {
    /// Source `DATABLOCK` short name.
    pub block: String,
    pub kind: StepKind,
    /// Logical block number, or the memory address on wide-addressing ECUs.
    pub address: u64,
    /// Length announced in RequestDownload — the decompressed size, not
    /// `payload.len()`.
    pub announced_size: u64,
    /// RequestDownload dataFormatIdentifier.
    pub data_format_identifier: u8,
    /// Bytes to transfer. Empty for [`StepKind::Erase`].
    pub payload: Vec<u8>,
    /// checkMemory record: signature then checksum. Empty when the session
    /// declares neither, in which case the step needs no checkMemory.
    pub check_record: Vec<u8>,
    /// What the ECU reports for this block once flashed.
    pub own_idents: Vec<Ident>,
}

impl FlashStep {
    pub fn compression_type(&self) -> u8 {
        self.data_format_identifier >> 4
    }

    pub fn encryption_type(&self) -> u8 {
        self.data_format_identifier & 0x0F
    }
}

/// Everything needed to flash one container, with nothing left to look up.
#[derive(Debug, Clone)]
pub struct FlashPlan {
    pub container: String,
    pub session: String,
    /// What the ECU must already report. Any one value of an ident matching is
    /// enough — see [`FlashPlan::accepts_ident`].
    pub expected_idents: Vec<Ident>,
    /// Seed/key bytecode, when the session declares one.
    pub sa2: Option<Vec<u8>>,
    pub alfids: Alfids,
    pub vw80126_version: SpecVersion,
    /// ECU-variant and base-variant names, for resolving addressing and
    /// services against the MCD data.
    pub layer_refs: Vec<String>,
    /// Which service reads each ident, from the container's connector.
    pub ident_descs: Vec<IdentDesc>,
    pub steps: Vec<FlashStep>,
}

impl FlashPlan {
    /// Builds the plan for a container's sole session.
    ///
    /// `alfid_fallback` supplies format identifiers for containers that
    /// declare none and whose spec version allows it; pass `None` to require
    /// the container to carry its own.
    pub fn build(container: &FlashContainer, alfid_fallback: Option<Alfids>) -> Result<Self> {
        let (mem, session) = container
            .sole_session()
            .ok_or(FlashError::UnsupportedContainer {
                what: "expected exactly one ECU-MEM with exactly one SESSION",
            })?;

        let alfids = match session.alfids()? {
            Some(a) => a,
            None => alfid_fallback.ok_or_else(|| FlashError::AlfidRequired {
                session: session.short_name.clone(),
                version: session.ecu_mem_spec_version,
            })?,
        };

        let mut steps = Vec::new();
        for block in mem.blocks_of(session)? {
            let kind = match block.block_type {
                BlockType::Driver => StepKind::Driver,
                BlockType::Erase => StepKind::Erase,
                BlockType::Data => StepKind::Download,
                BlockType::FlashData => StepKind::EraseAndDownload,
                BlockType::Other(ref t) => {
                    return Err(FlashError::UnknownBlockType {
                        block: block.short_name.clone(),
                        block_type: t.clone(),
                    })
                }
            };

            // One segment per block in every container seen. Several would
            // need a rule for splitting the payload across them, which the
            // data does not state.
            let [segment] = block.segments.as_slice() else {
                return Err(FlashError::UnsupportedContainer {
                    what: "a DATABLOCK with other than one SEGMENT",
                });
            };

            let flashdata = mem.payload_of(block)?;
            let payload = if kind.downloads() {
                flashdata.data.clone()
            } else {
                Vec::new()
            };

            let announced_size = if kind.downloads() {
                segment
                    .uncompressed_size
                    .ok_or_else(|| FlashError::MissingSize {
                        block: block.short_name.clone(),
                    })?
            } else {
                segment.uncompressed_size.unwrap_or(0)
            };

            // The address is the logical block index where one is stated;
            // SOURCE-START-ADDRESS otherwise.
            let address = block
                .logical_block_index
                .unwrap_or(segment.source_start_address);

            steps.push(FlashStep {
                block: block.short_name.clone(),
                kind,
                address,
                announced_size,
                data_format_identifier: flashdata.data_format_identifier(),
                payload,
                check_record: session.check_memory_record(&block.short_name),
                own_idents: block.own_idents.clone(),
            });
        }

        Ok(Self {
            container: container.short_name.clone(),
            session: session.short_name.clone(),
            expected_idents: session.expected_idents.clone(),
            sa2: session.sa2.clone(),
            alfids,
            vw80126_version: session.vw80126_version,
            layer_refs: container.layer_refs_for(mem).to_vec(),
            ident_descs: container.ident_descs_for(mem).to_vec(),
            steps,
        })
    }

    /// The service that reads the expected ident named `short_name`, from the
    /// container's `IDENT-DESC` list.
    pub fn ident_reader(&self, short_name: &str) -> Option<&str> {
        self.ident_descs
            .iter()
            .find(|d| d.ident_if_snref.as_deref() == Some(short_name))
            .and_then(|d| d.diag_comm_snref.as_deref())
    }

    /// Whether `value` read from the ECU satisfies the ident named
    /// `short_name`. Comparison is right-trimmed on both sides, since ident
    /// values are space-padded to a fixed width.
    ///
    /// An ident the session does not declare is vacuously accepted.
    pub fn accepts_ident(&self, short_name: &str, value: &str) -> bool {
        let Some(ident) = self
            .expected_idents
            .iter()
            .find(|i| i.short_name == short_name)
        else {
            return true;
        };
        ident
            .values
            .iter()
            .any(|v| v.trim_end() == value.trim_end())
    }

    /// The base variant this container targets, for looking up CAN addressing
    /// and services.
    pub fn base_variant(&self) -> Option<&str> {
        self.layer_refs
            .iter()
            .map(String::as_str)
            .find(|l| l.starts_with("BV_"))
    }

    /// Total bytes to transfer.
    pub fn total_payload_bytes(&self) -> usize {
        self.steps.iter().map(|s| s.payload.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alfid::FormatId;

    fn plan_of(xml: &str) -> FlashPlan {
        let c = FlashContainer::parse(xml).unwrap();
        FlashPlan::build(&c, None).unwrap()
    }

    #[test]
    fn legacy_plan_orders_erase_before_data() {
        let plan = plan_of(crate::test_fixtures::LEGACY);
        let kinds: Vec<_> = plan.steps.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [StepKind::Driver, StepKind::Erase, StepKind::Download]
        );

        let driver = &plan.steps[0];
        assert_eq!(driver.address, 0x30);
        assert_eq!(driver.payload, [1, 2, 3, 4]);

        let erase = &plan.steps[1];
        assert_eq!(erase.address, 1);
        assert!(erase.payload.is_empty(), "erase carries no payload");

        let data = &plan.steps[2];
        assert_eq!(data.address, 1);
        assert_eq!(data.announced_size, 130_560);
        assert_eq!(data.data_format_identifier, 0xAA);
        assert_eq!(data.compression_type(), 0x0A);
        assert_eq!(data.payload.len(), 8);
        assert_eq!(
            data.check_record,
            [0xAA, 0xBB, 0xCC, 0xDD, 0xE3, 0xB4, 0xA4, 0x8C]
        );

        assert_eq!(plan.alfids.download, FormatId::from_byte(0x41));
        assert_eq!(plan.base_variant(), Some("BV_TestUDS"));
        assert_eq!(plan.total_payload_bytes(), 12);
    }

    #[test]
    fn modern_plan_erases_and_downloads_in_one_step() {
        let plan = plan_of(crate::test_fixtures::MODERN);
        assert_eq!(plan.steps.len(), 1);
        let step = &plan.steps[0];
        assert_eq!(step.kind, StepKind::EraseAndDownload);
        assert!(step.kind.erases() && step.kind.downloads());
        assert_eq!(step.address, 1);
        assert_eq!(step.announced_size, 1_048_320);
        assert_eq!(plan.alfids.check, FormatId::default());
    }

    #[test]
    fn idents_compare_right_trimmed() {
        let plan = plan_of(crate::test_fixtures::LEGACY);
        assert!(plan.accepts_ident("EI_VWSparePartNumbe", "1K0906259Q"));
        assert!(plan.accepts_ident("EI_VWSparePartNumbe", "1K0906259Q  "));
        assert!(plan.accepts_ident("EI_VWSparePartNumbe", "06K907425J"));
        assert!(!plan.accepts_ident("EI_VWSparePartNumbe", "5G0906259Q"));
        // Not declared, so nothing to contradict.
        assert!(plan.accepts_ident("EI_Absent", "anything"));
    }

    #[test]
    fn a_container_without_alfid_needs_a_fallback() {
        let xml = crate::test_fixtures::LEGACY.replace(
            r#"<SECURITY-METHOD TYPE="A_ASCIISTRING">ALFID</SECURITY-METHOD>"#,
            r#"<SECURITY-METHOD TYPE="A_ASCIISTRING">OTHER</SECURITY-METHOD>"#,
        );
        let c = FlashContainer::parse(&xml).unwrap();
        assert!(FlashPlan::build(&c, None).is_err());

        let fallback = Alfids::parse(&[0x01, 0x31, 0x01], SpecVersion::V1_2_0).unwrap();
        let plan = FlashPlan::build(&c, Some(fallback)).unwrap();
        assert_eq!(plan.alfids.download.length_bytes, 3);
    }
}

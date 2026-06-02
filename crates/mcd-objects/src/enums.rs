//! Enum decoders for MCD object fields.
//!
//! Every decoder rejects unknown values with `ObjError::BadEnum` and returns a
//! canonical `eXXX` token string. The `u16` object-type catalog
//! (`object_types`) lives in [`crate::dispatch`] paired with each type's
//! loader.

use crate::error::{ObjError, Result};

fn bad(enum_name: &'static str, value: u32) -> ObjError {
    ObjError::BadEnum { enum_name, value }
}

/// `location_types` — used by `MCD_ACCESS_KEY`.
pub fn location_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x0101 => "ECU_BASE_VARIANT",
        0x0102 => "ECU_VARIANT",
        0x0103 => "FUNCTIONAL_GROUP",
        0x0104 => "MULTIPLE_ECU_JOB",
        0x0105 => "PROTOCOL",
        _ => return Err(bad("location_type", value)),
    })
}

pub fn mcd_location_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x0101 => "eECU_BASE_VARIANT",
        0x0102 => "eECU_VARIANT",
        0x0103 => "eFUNCTIONAL_GROUP",
        0x0104 => "eMULTIPLE_ECU_JOB",
        0x0105 => "ePROTOCOL",
        _ => return Err(bad("MCDLocationType", value)),
    })
}

pub fn mcd_gateway_mode(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6E01 => "eTRANSPARENT_GATEWAY",
        0x6E02 => "eVISIBLE_GATEWAY",
        0x6E03 => "eNO_GATEWAY",
        _ => return Err(bad("MCDGatewayMode", value)),
    })
}

pub fn mcd_parameter_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x7001 => "eVALUE",
        0x7002 => "eRESERVED",
        0x7003 => "eCODED_CONST",
        0x7004 => "ePHYS_CONST",
        0x7005 => "eLENGTH_KEY",
        0x7006 => "eMATCHING_REQUEST_PARAM",
        0x7007 => "eSYSTEM",
        0x7008 => "eDYNAMIC",
        0x7009 => "eTABLE_KEY",
        0x7010 => "eTABLE_STRUCT",
        0x7011 => "eTABLE_ENTRY",
        0x7012 => "eGENERATED",
        0x7013 => "eNRC_CONST",
        _ => return Err(bad("MCDParameterType", value)),
    })
}

/// `get_MCDConnectorPinType` — the source routine only *validates* the value
/// and (because of a missing `return`) always yields `None`. Replicated here.
pub fn validate_connector_pin_type(value: u32) -> Result<()> {
    match value {
        0x7400..=0x7408 => Ok(()),
        _ => Err(bad("MCDConnectorPinType", value)),
    }
}

pub fn mcd_limit_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6D01 => "eLIMIT_OPEN",
        0x6D02 => "eLIMIT_CLOSED",
        0x6D03 => "eLIMIT_INFINITE",
        _ => return Err(bad("MCDLimitType", value)),
    })
}

pub fn mcd_range_info(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x0602 => "eVALUE_VALID",
        0x0603 => "eVALUE_NOT_DEFINED",
        0x0604 => "eVALUE_NOT_AVAILABLE",
        0x0605 => "eVALUE_NOT_VALID",
        0x0606 => "eVALUE_NOT_INITIALIZED",
        0x0607 => "eVALUE_CODED_TO_PHYSICAL_FAILED",
        _ => return Err(bad("MCDRangeInfo", value)),
    })
}

pub fn mcd_repetition_mode(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6601 => "eSINGLE",
        0x6602 => "eREPEATED",
        _ => return Err(bad("MCDRepetitionMode", value)),
    })
}

pub fn mcd_addressing_mode(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6001 => "eUNDEFINED",
        0x6002 => "ePHYSICAL",
        0x6003 => "eFUNCTIONAL",
        0x6004 => "eFUNCTIONAL_OR_PHYSICAL",
        _ => return Err(bad("MCDAddressingMode", value)),
    })
}

pub fn mcd_runtime_mode(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6901 => "eNONCYCLIC",
        0x6902 => "eCYCLIC",
        _ => return Err(bad("MCDRuntimeMode", value)),
    })
}

pub fn mcd_transmission_mode(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6A01 => "eNO_TRANSMISSION",
        0x6A02 => "eRECEIVE",
        0x6A03 => "eSEND",
        0x6A04 => "eSEND_AND_RECEIVE",
        0x6A05 => "eSEND_OR_RECEIVE",
        _ => return Err(bad("MCDTransmissionMode", value)),
    })
}

pub fn mcd_unit_group_category(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x0F00 => "eCOUNTRY",
        0x0F01 => "eEQUIVALENT_UNITS",
        _ => return Err(bad("MCDUnitGroupCategory", value)),
    })
}

pub fn mcd_response_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x6F01 => "ePOSITIVE_RESPONSE",
        0x6F02 => "eLOCAL_NEG_RESPONSE",
        0x6F03 => "eGLOBAL_NEG_RESPONSE",
        _ => return Err(bad("MCDResponseType", value)),
    })
}

pub fn edb_compu_category(value: u32) -> Result<&'static str> {
    Ok(match value {
        0 => "eIDENTICAL",
        1 => "eLINEAR",
        2 => "eSCALE_LINEAR",
        3 => "eTEXTTAB",
        4 => "eCOMPUCODE",
        5 => "eTAB_INTP",
        6 => "eRAT_FUNC",
        7 => "eSCALE_RAT_FUNC",
        _ => return Err(bad("EDbCompuCategory", value)),
    })
}

pub fn edb_diag_coded_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0 => "eLEADING_LENGTH_INFO_TYPE",
        1 => "eMIN_MAX_LENGTH_TYPE",
        2 => "eSTANDARD_LENGTH_TYPE",
        3 => "ePARAM_LENGTH_INFO_TYPE",
        _ => return Err(bad("EDbDiagCodedType", value)),
    })
}

pub fn edb_termination(value: u32) -> Result<&'static str> {
    Ok(match value {
        0 => "eENDOFPDU",
        1 => "eZERO",
        2 => "eHEX_FF",
        _ => return Err(bad("EDbTermination", value)),
    })
}

pub fn edb_encoding(value: u32) -> Result<&'static str> {
    Ok(match value {
        0 => "eBCD_P",
        1 => "eBCD_UP",
        2 => "e1C",
        3 => "e2C",
        4 => "eSM",
        5 => "eUTF_8",
        6 => "eUCS_2",
        7 => "eIEEE754",
        8 => "eISO_8859_1",
        9 => "eISO_8859_2",
        10 => "eWINDOWS_1252",
        11 => "eNONE",
        _ => return Err(bad("EDbEncoding", value)),
    })
}

pub fn mcd_data_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x0001 => "eA_ASCIISTRING",
        0x0002 => "eA_BITFIELD",
        0x0003 => "eA_BYTEFIELD",
        0x0004 => "eA_FLOAT32",
        0x0005 => "eA_FLOAT64",
        0x0006 => "eA_INT16",
        0x0007 => "eA_INT32",
        0x0008 => "eA_INT64",
        0x0009 => "eA_INT8",
        0x000A => "eA_UINT16",
        0x000B => "eA_UINT32",
        0x000C => "eA_UINT64",
        0x000D => "eA_UINT8",
        0x000E => "eA_UNICODE2STRING",
        0x000F => "eFIELD",
        0x0010 => "eMULTIPLEXER",
        0x0011 => "eSTRUCTURE",
        0x0012 => "eTEXTTABLE",
        0x0013 => "eA_BOOLEAN",
        0x0014 => "eDTC",
        0x0015 => "eENVDATA",
        0x0016 => "eEND_OF_PDU",
        0x0017 => "eTABLE",
        0x0018 => "eENVDATADESC",
        0x0019 => "eKEY",
        0x001A => "eLENGTHKEY",
        0x001B => "eTABLE_ROW",
        0x001C => "eSTRUCT_FIELD",
        0x001D => "eA_UTF8STRING",
        0x00FF => "eNO_TYPE",
        _ => return Err(bad("MCDDataType", value)),
    })
}

pub fn edb_data_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0 => "eDB_INT32",
        1 => "eDB_UINT32",
        2 => "eDB_FLOAT32",
        3 => "eDB_FLOAT64",
        4 => "eDB_ASCIISTRING",
        5 => "eDB_UTF8STRING",
        6 => "eDB_UNICODE2STRING",
        7 => "eDB_BYTEFIELD",
        8 => "eDB_BITFIELD",
        _ => return Err(bad("EDbDataType", value)),
    })
}

/// `get_mcd_value_data_type_enum` — values > 18 are "no type"; 9/13/15-18 are
/// invalid; the rest map through `MCDDataType`.
pub fn mcd_value_data_type(value: u32) -> Result<&'static str> {
    if value > 18 {
        return Ok("eNO_TYPE");
    }
    if matches!(value, 9 | 13 | 15 | 16 | 17 | 18) {
        return Err(bad("MCDValueDataType", value));
    }
    mcd_data_type(value)
}

pub fn map_edb_data_type_to_mcd_data_type(edb: u32) -> Result<u32> {
    Ok(match edb & 0xFF {
        0 => 7,
        1 => 11,
        2 => 4,
        3 => 5,
        4 => 1,
        5 => 0x1D,
        6 => 14,
        7 => 3,
        8 => 2,
        _ => return Err(bad("EDbDataType", edb)),
    })
}

pub fn map_edb_physical_data_type_to_edb_data_type(edb: u32) -> Result<u32> {
    Ok(match edb & 0xFF {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 6,
        5 => 7,
        _ => return Err(bad("EDbPhysicalDataType", edb)),
    })
}

pub fn map_edb_physical_data_type_to_mcd_data_type(edb: u32) -> Result<u32> {
    Ok(match edb & 0xFF {
        0 => 7,
        1 => 11,
        2 => 4,
        3 => 5,
        4 => 14,
        5 => 3,
        _ => return Err(bad("EDbPhysicalDataType", edb)),
    })
}

/// `get_MCDObjectType` — the type-code space embedded inside a
/// `DbDiagComObjectReference` (distinct from the `object_types` stream tags).
pub fn mcd_object_type(value: u32) -> Result<&'static str> {
    Ok(match value {
        0x04CA => "eMCDACCESSKEY",
        0x04CB => "eMCDACCESSKEYS",
        0x0DAC => "eMCDAUDIENCE",
        0x0403 => "eMCDCOLLECTION",
        0x0404 => "eMCDCOMMUNICATIONEXCEPTION",
        0x0DA4 => "eMCDCONFIGURATIONIDITEM",
        0x0DA2 => "eMCDCONFIGURATIONITEM",
        0x0DA1 => "eMCDCONFIGURATIONRECORD",
        0x0DA0 => "eMCDCONFIGURATIONRECORDS",
        0x0D8D => "eMCDCONSTRAINT",
        0x0C84 => "eMCDCONTROLPRIMITIVE",
        0x0405 => "eMCDDATABASEEXCEPTION",
        0x0DA5 => "eMCDDATAIDITEM",
        0x0C80 => "eMCDDATAPRIMITIVE",
        0x0C8D => "eMCDDBACCESSLEVEL",
        0x0DAD => "eMCDDBADDITIONALAUDIENCE",
        0x0DAE => "eMCDDBADDITIONALAUDIENCES",
        0x0E02 => "eMCDDBBASEFUNCTIONNODE",
        0x0DF5 => "eMCDDBCODEINFORMATION",
        0x0DFA => "eMCDDBCODEINFORMATIONS",
        0x0D96 => "eMCDDBCODINGDATA",
        0x0DD4 => "eMCDDBCOMPONENTCONNECTOR",
        0x0DD3 => "eMCDDBCOMPONENTCONNECTORS",
        0x0DF0 => "eMCDDBCONFIGURATIONDATA",
        0x0DF1 => "eMCDDBCONFIGURATIONDATAS",
        0x0D99 => "eMCDDBCONFIGURATIONIDITEM",
        0x0D97 => "eMCDDBCONFIGURATIONITEM",
        0x0D92 => "eMCDDBCONFIGURATIONRECORD",
        0x0DF2 => "eMCDDBCONFIGURATIONRECORDS",
        0x0C85 => "eMCDDBCONTROLPRIMITIVE",
        0x0C95 => "eMCDDBCONTROLPRIMITIVES",
        0x0D9A => "eMCDDBDATAIDITEM",
        0x0C82 => "eMCDDBDATAPRIMITIVE",
        0x0CA2 => "eMCDDBDATAPRIMITIVES",
        0x0D95 => "eMCDDBDATARECORD",
        0x0D94 => "eMCDDBDATARECORDS",
        0x0CAD => "eMCDDBDIAGCOMPRIMITIVE",
        0x0482 => "eMCDDBDIAGCOMPRIMITIVES",
        0x0DC7 => "eMCDDBDIAGOBJECTCONNECTOR",
        0x0C83 => "eMCDDBDIAGSERVICE",
        0x0C94 => "eMCDDBDIAGSERVICES",
        0x04CC => "eMCDDBDIAGTROUBLECODE",
        0x0DC9 => "eMCDDBDIAGTROUBLECODECONNECTOR",
        0x0DC8 => "eMCDDBDIAGTROUBLECODECONNECTORS",
        0x04CD => "eMCDDBDIAGTROUBLECODES",
        0x0CA5 => "eMCDDBDYNIDCLEARCOMPRIMITIVE",
        0x0C8F => "eMCDDBDYNIDDEFINECOMPRIMITIVE",
        0x0C90 => "eMCDDBDYNIDREADCOMPRIMITIVE",
        0x0CA3 => "eMCDDBECU",
        0x0484 => "eMCDDBECUBASEVARIANT",
        0x0485 => "eMCDDBECUBASEVARIANTS",
        0x0C8B => "eMCDDBECUMEM",
        0x0C8C => "eMCDDBECUMEMS",
        0x0DF3 => "eMCDDBECUSTATE",
        0x0DFF => "eMCDDBECUSTATECHART",
        0x0DFE => "eMCDDBECUSTATECHARTS",
        0x0E00 => "eMCDDBECUSTATES",
        0x0DFD => "eMCDDBECUSTATETRANSITION",
        0x0DFB => "eMCDDBECUSTATETRANSITIONACTION",
        0x0DF8 => "eMCDDBECUSTATETRANSITIONACTIONS",
        0x0DF7 => "eMCDDBECUSTATETRANSITIONS",
        0x0486 => "eMCDDBECUVARIANT",
        0x0487 => "eMCDDBECUVARIANTS",
        0x0DCB => "eMCDDBENVDATACONNECTOR",
        0x0DCA => "eMCDDBENVDATACONNECTORS",
        0x048D => "eMCDDBENVDATADESC",
        0x048E => "eMCDDBENVDATADESCS",
        0x0DF4 => "eMCDDBEXTERNALACCESSMETHOD",
        0x0CB6 => "eMCDDBFAULTMEMORIES",
        0x0CB4 => "eMCDDBFAULTMEMORY",
        0x04B7 => "eMCDDBFLASHCHECKSUM",
        0x04B8 => "eMCDDBFLASHCHECKSUMS",
        0x04B9 => "eMCDDBFLASHDATA",
        0x04BA => "eMCDDBFLASHDATABLOCK",
        0x04BB => "eMCDDBFLASHDATABLOCKS",
        0x04BC => "eMCDDBFLASHFILTER",
        0x04BD => "eMCDDBFLASHFILTERS",
        0x04BE => "eMCDDBFLASHIDENT",
        0x04BF => "eMCDDBFLASHIDENTS",
        0x04C0 => "eMCDDBFLASHJOB",
        0x04C1 => "eMCDDBFLASHSECURITIES",
        0x04C2 => "eMCDDBFLASHSECURITY",
        0x04C3 => "eMCDDBFLASHSEGMENT",
        0x04C4 => "eMCDDBFLASHSEGMENTS",
        0x04C5 => "eMCDDBFLASHSESSION",
        0x04C6 => "eMCDDBFLASHSESSIONCLASS",
        0x04C7 => "eMCDDBFLASHSESSIONCLASSES",
        0x04C8 => "eMCDDBFLASHSESSIONS",
        0x0488 => "eMCDDBFUNCTIONALCLASS",
        0x0489 => "eMCDDBFUNCTIONALCLASSES",
        0x048A => "eMCDDBFUNCTIONALGROUP",
        0x048B => "eMCDDBFUNCTIONALGROUPS",
        0x0DCF => "eMCDDBFUNCTIONDIAGCOMCONNECTOR",
        0x0DCE => "eMCDDBFUNCTIONDIAGCOMCONNECTORS",
        0x0DBC => "eMCDDBFUNCTIONDICTIONARIES",
        0x0DBD => "eMCDDBFUNCTIONDICTIONARY",
        0x0DC3 => "eMCDDBFUNCTIONINPARAMETER",
        0x0DC2 => "eMCDDBFUNCTIONINPARAMETERS",
        0x0DD1 => "eMCDDBFUNCTIONNODE",
        0x0DD2 => "eMCDDBFUNCTIONNODEGROUP",
        0x0DD8 => "eMCDDBFUNCTIONNODEGROUPS",
        0x0DD7 => "eMCDDBFUNCTIONNODES",
        0x0DC5 => "eMCDDBFUNCTIONOUTPARAMETER",
        0x0DC4 => "eMCDDBFUNCTIONOUTPARAMETERS",
        0x048F => "eMCDDBHEXSERVICE",
        0x0C98 => "eMCDDBIDENTDESCRIPTION",
        0x0DE7 => "eMCDDBINTERFACECABLE",
        0x0DE8 => "eMCDDBINTERFACECABLES",
        0x0DE9 => "eMCDDBINTERFACECONNECTORPIN",
        0x0DEA => "eMCDDBINTERFACECONNECTORPINS",
        0x0D9E => "eMCDDBITEMVALUE",
        0x0D9F => "eMCDDBITEMVALUES",
        0x0C9E => "eMCDDBJOB",
        0x0C9D => "eMCDDBJOBS",
        0x0406 => "eMCDDBLOCATION",
        0x0407 => "eMCDDBLOCATIONS",
        0x0408 => "eMCDDBLOGICALLINK",
        0x0409 => "eMCDDBLOGICALLINKS",
        0x0D8C => "eMCDDBMATCHINGPARAMETER",
        0x0D8B => "eMCDDBMATCHINGPARAMETERS",
        0x0D8A => "eMCDDBMATCHINGPATTERN",
        0x0D89 => "eMCDDBMATCHINGPATTERNS",
        0x0490 => "eMCDDBMULTIPLEECUJOB",
        0x042D => "eMCDDBOBJECT",
        0x0D9B => "eMCDDBOPTIONITEM",
        0x0D9D => "eMCDDBOPTIONITEMS",
        0x0CAE => "eMCDDBPARAMETER",
        0x0480 => "eMCDDBPARAMETERS",
        0x0DAB => "eMCDDBPHYSICALDIMENSION",
        0x0C9A => "eMCDDBPHYSICALMEMORIES",
        0x0C99 => "eMCDDBPHYSICALMEMORY",
        0x0C9B => "eMCDDBPHYSICALSEGMENT",
        0x0C9C => "eMCDDBPHYSICALSEGMENTS",
        0x0DEB => "eMCDDBPHYSICALVEHICLELINK",
        0x040A => "eMCDDBPHYSICALVEHICLELINKORINTERFACE",
        0x040B => "eMCDDBPHYSICALVEHICLELINKORINTERFACES",
        0x0DFC => "eMCDDBPRECONDITIONDEFINITION",
        0x0DF6 => "eMCDDBPRECONDITIONDEFINITIONS",
        0x040C => "eMCDDBPROJECT",
        0x042B => "eMCDDBPROJECTCONFIGURATION",
        0x040D => "eMCDDBPROJECTDESCRIPTION",
        0x040E => "eMCDDBPROJECTDESCRIPTIONS",
        0x0493 => "eMCDDBPROTOCOLPARAMETERSET",
        0x0C89 => "eMCDDBREQUEST",
        0x0494 => "eMCDDBREQUESTPARAMETER",
        0x0C8E => "eMCDDBREQUESTPARAMETERS",
        0x0495 => "eMCDDBRESPONSE",
        0x0496 => "eMCDDBRESPONSEPARAMETER",
        0x0497 => "eMCDDBRESPONSEPARAMETERS",
        0x0498 => "eMCDDBRESPONSES",
        0x0499 => "eMCDDBSERVICE",
        0x049A => "eMCDDBSERVICES",
        0x049B => "eMCDDBSINGLEECUJOB",
        0x0CA9 => "eMCDDBSPECIALDATA",
        0x0CAA => "eMCDDBSPECIALDATAELEMENT",
        0x0CA8 => "eMCDDBSPECIALDATAGROUP",
        0x0CAB => "eMCDDBSPECIALDATAGROUPCAPTION",
        0x0CA7 => "eMCDDBSPECIALDATAGROUPS",
        0x049C => "eMCDDBSTARTCOMMUNICATION",
        0x049D => "eMCDDBSTOPCOMMUNICATION",
        0x0DE3 => "eMCDDBSUBCOMPONENT",
        0x0DD6 => "eMCDDBSUBCOMPONENTPARAMCONNECTOR",
        0x0DD9 => "eMCDDBSUBCOMPONENTPARAMCONNECTORS",
        0x0DD5 => "eMCDDBSUBCOMPONENTS",
        0x0D98 => "eMCDDBSYSTEMITEM",
        0x0D9C => "eMCDDBSYSTEMITEMS",
        0x0CB0 => "eMCDDBTABLE",
        0x0CB5 => "eMCDDBTABLEPARAMETER",
        0x0CB3 => "eMCDDBTABLEPARAMETERS",
        0x0CB1 => "eMCDDBTABLEROWCONNECTOR",
        0x0CB2 => "eMCDDBTABLEROWCONNECTORS",
        0x0CAF => "eMCDDBTABLES",
        0x04CF => "eMCDDBUNIT",
        0x0CA0 => "eMCDDBUNITGROUP",
        0x0C9F => "eMCDDBUNITGROUPS",
        0x042F => "eMCDDBUNITS",
        0x049E => "eMCDDBVARIANTIDENTIFICATION",
        0x049F => "eMCDDBVARIANTIDENTIFICATIONANDSELECTION",
        0x04A0 => "eMCDDBVEHICLECONNECTOR",
        0x04A1 => "eMCDDBVEHICLECONNECTORPIN",
        0x04A2 => "eMCDDBVEHICLECONNECTORPINS",
        0x04C9 => "eMCDDBVEHICLECONNECTORS",
        0x0410 => "eMCDDBVEHICLEINFORMATION",
        0x0411 => "eMCDDBVEHICLEINFORMATIONS",
        0x0CAC => "eMCDDIAGCOMPRIMITIVE",
        0x0C96 => "eMCDDIAGCOMPRIMITIVES",
        0x0C81 => "eMCDDIAGSERVICE",
        0x0CA6 => "eMCDDYNIDCLEARCOMPRIMITIVE",
        0x0C91 => "eMCDDYNIDDEFINECOMPRIMITIVE",
        0x0C92 => "eMCDDYNIDREADCOMPRIMITIVE",
        0x0412 => "eMCDERROR",
        0x04CE => "eMCDERRORS",
        0x0413 => "eMCDEXCEPTION",
        0x04AD => "eMCDFLASHJOB",
        0x0E01 => "eMCDFLASHSEGMENTITERATOR",
        0x04A6 => "eMCDHEXSERVICE",
        0x0DE5 => "eMCDINTERFACE",
        0x0DE2 => "eMCDINTERFACERESOURCE",
        0x0DE4 => "eMCDINTERFACERESOURCES",
        0x0DE6 => "eMCDINTERFACES",
        0x0C97 => "eMCDINTERVAL",
        0x0DAF => "eMCDINTERVALS",
        0x0CA1 => "eMCDJOB",
        0x04A7 => "eMCDJOBAPI",
        0x0414 => "eMCDLOGICALLINK",
        0x0DEC => "eMCDMESSAGEFILTER",
        0x0DED => "eMCDMESSAGEFILTERS",
        0x0DEF => "eMCDMESSAGEFILTERVALUES",
        0x0DE1 => "eMCDMONITORINGLINK",
        0x04A8 => "eMCDMULTIPLEECUJOB",
        0x0417 => "eMCDNAMEDCOLLECTION",
        0x0418 => "eMCDNAMEDOBJECT",
        0x042C => "eMCDOBJECT",
        0x0DA3 => "eMCDOPTIONITEM",
        0x0DF9 => "eMCDOPTIONITEMS",
        0x042E => "eMCDPARAMETER",
        0x041B => "eMCDPARAMETERIZATIONEXCEPTION",
        0x041C => "eMCDPROGRAMVIOLATIONEXCEPTION",
        0x041D => "eMCDPROJECT",
        0x04A9 => "eMCDPROTOCOLPARAMETERSET",
        0x0DA8 => "eMCDREADDIAGCOMPRIMITIVES",
        0x0C8A => "eMCDREQUEST",
        0x04AA => "eMCDREQUESTPARAMETER",
        0x04AB => "eMCDREQUESTPARAMETERS",
        0x041E => "eMCDRESPONSE",
        0x041F => "eMCDRESPONSEPARAMETER",
        0x0420 => "eMCDRESPONSEPARAMETERS",
        0x0421 => "eMCDRESPONSES",
        0x0422 => "eMCDRESULT",
        0x0423 => "eMCDRESULTS",
        0x04AC => "eMCDRESULTSTATE",
        0x0D8E => "eMCDSCALECONSTRAINT",
        0x0D8F => "eMCDSCALECONSTRAINTS",
        0x04AE => "eMCDSERVICE",
        0x0424 => "eMCDSHAREEXCEPTION",
        0x04B0 => "eMCDSINGLEECUJOB",
        0x04B1 => "eMCDSTARTCOMMUNICATION",
        0x04B2 => "eMCDSTOPCOMMUNICATION",
        0x0425 => "eMCDSYSTEM",
        0x0427 => "eMCDSYSTEMEXCEPTION",
        0x0DA6 => "eMCDSYSTEMITEM",
        0x0DAA => "eMCDSYSTEMITEMS",
        0x04B3 => "eMCDTEXTTABLEELEMENT",
        0x04B4 => "eMCDTEXTTABLEELEMENTS",
        0x0428 => "eMCDVALUE",
        0x0429 => "eMCDVALUES",
        0x04B5 => "eMCDVARIANTIDENTIFICATION",
        0x04B6 => "eMCDVARIANTIDENTIFICATIONANDSELECTION",
        0x042A => "eMCDVERSION",
        0x0DA7 => "eMCDWRITEDIAGCOMPRIMITIVES",
        _ => return Err(bad("MCDObjectType", value)),
    })
}

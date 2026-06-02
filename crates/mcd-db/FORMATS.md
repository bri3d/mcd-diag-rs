# MCD_Data_Output — File Format Reference

This document describes the on-disk shape of the `MCD_Data_Output/` dump
that the `mcd-db` crate parses, so future readers don't have to
spelunk through ~20 GB of files to rediscover the formats.

The dump is produced by an external Python decompiler that walks an
ASAM-2 MCD database and writes one file per object.  Two distinct
serialisation styles are used:

* **JSON** — strict array/object dumps with one quirk (raw `Infinity` /
  `NaN`).  Used for the cleanest tables (`PIDs/`).
* **Python `pprint`-style** — line-oriented `repr` dump, **not** valid
  Python source and not JSON either.  Used for everything else
  (`DTCs/`, `Adapts/`, `Coding/`, `FreezeFrame/`, `Patterns/`,
  `Projects/`).

The file extension `.c` on the pprint files is misleading — those are
NOT C source.

> **Note — runtime vs. raw formats.** This document describes the *raw* MCD
> dump, the input to the `mcd-extract` pipeline. At **runtime** `mcd-db`
> no longer reads that dump directly: it reads the data set `mcd-extract`
> emits, where every section is **JSON** (`*.json`) or, in the packed runtime
> ZIP built by `pack-data`, the compact binary **postcard** form
> (`*.postcard`). Both come from the single schema in the `mcd-schema`
> crate; the loader picks the deserializer by file extension (see the
> `decode` module). See the repo `CLAUDE.md` "Section file formats" section.

---

## 1. Top-level directory layout

```
MCD_Data_Output/
├── Adapts/         862 MB     pprint (ECU adaptation parameters)
├── Coding/          47 MB     pprint (variant coding values)
├── DTCs/           178 MB     pprint (DTC tables per ECU variant)
├── DTCs no trans/  151 MB     pprint (DTC tables without translation)
├── FreezeFrame/   1018 MB     pprint (freeze-frame data parameter lists)
├── HSQLDB/         6.9 MB     binary HSQLDB dump (translations)
├── PIDs/           8.3 GB     JSON (Measured Value Blocks / DIDs)
├── Patterns/       9.0 MB     pprint (ECU-variant identification patterns)
└── Projects/       9.6 GB     pprint (full shared diagnostic DB)
```

Inside every section except `HSQLDB` and `Projects`, the layout is

```
<section>/<platform>/<base-variant>/<file>
```

where `<platform>` is one of `VW37X`, `AU37X`, `VW38X`, `AU38X` and
`<base-variant>` is `BV_EnginContrModul1UDS`, `BV_GatewUDS`, etc.

`Projects/<platform>/` is a flat directory of `*.bv.c` (per-BV full
ODX), `*.sd.c` (shared databases), `*.es.c` (ECU shared) files — these
are huge (the BV for ECM is 89 million lines) and **`mcd-db` does
not parse them**.  Use them only for offline reference.

---

## 2. PIDs (`MWB_*.json`) — Measured Value Block definitions

**Location:** `PIDs/<platform>/<BV>/MWB_*.json`

**Two naming conventions:**

| Filename | Scope |
|---|---|
| `MWB_BV_<bv_name>.json`           | Base-variant DIDs (apply to every EV) |
| `MWB_EV_<ev_short_name>.json`     | ECU-variant-specific DIDs (overlay) |

The Rust loader is `mcd_db::mwb::load_mwb_file`.  Each file is a
top-level JSON **array** of DID definitions.

### 2.1 DID entry

```jsonc
{
  "did": 382,                         // decimal — use did_u16() for UDS
  "long_name": "Function_On_Demand_slave_error_counter",
  "long_name_id": "MAS17268",         // translation key (resolves via HSQLDB)
  "description": "<p>Dia_Mes_20893; ...</p>",  // may contain inline HTML
  "byte_position": null,              // unused at top level
  "bit_position": 0,
  "structure": { /* Structure object */ }
}
```

### 2.2 Structure

```jsonc
{
  "type": "STRUCTURE",
  "long_name": "STRUCTURE UINT DEC 2 Bytes [0;65535]",
  "description": null,
  "byte_size": 2,                     // fixed size in bytes; null for variable
  "parameters": [ /* Parameter objects */ ]
}
```

### 2.3 Parameter

```jsonc
{
  "type": "PARAMETER",
  "long_name": "FoD_Slave_error_counter",
  "long_name_id": "MAS17268",
  "description": "<p>FoD Slave Error Counter</p>",
  "byte_position": 0,
  "bit_position": 0,
  "parameter_type": "VALUE",          // also "RESERVED"
  "default_value": null,              // or { "data_type": "...", "value": ... }
  "dop": { /* DOP object — five sub-types */ }
}
```

`parameter_type` values seen:

* `VALUE` — normal payload.
* `RESERVED` — padding bits; the DOP is minimal (often only
  `coded_base_data_type` + `bit_length`), so almost every DOP field is
  `#[serde(default)]` in the Rust model.

### 2.4 DOP (`dop.type` discriminator)

Five variants, distinguished by the `type` field:

| `type`                       | Meaning |
|------------------------------|---------|
| `"DOP"`                      | Leaf — describes a raw bit field |
| `"STRUCTURE"`                | Nested structure with its own `parameters` |
| `"END-OF-PDU-FIELD"`         | Variable-count repetition of `structure`; consumes the rest of the PDU |
| `"MUX"`                      | Multiplexer keyed by `switch_key` (a leaf DOP); one of `cases` is decoded |
| `"STATIC-FIELD"`             | Fixed count of identical structures (`fixed_number_of_items`) |
| `"DYNAMIC-LENGTH-FIELD"`     | Variable count, length inferred from another field in the PDU |
| `"DYNAMIC-ENDMARKER-FIELD"`  | Variable count, terminated by `termination_value` sentinel |

#### Leaf DOP fields

```jsonc
{
  "type": "DOP",
  "coded_base_data_type": "A_UINT32",     // A_UINT32 | A_INT32 | A_BITFIELD | A_BYTEFIELD | A_ASCIISTRING
  "diag_coded_type": "STANDARD-LENGTH-TYPE", // or MIN-MAX-LENGTH-TYPE
  "bit_length": 16,                       // null only for variable-length strings
  "bit_mask": "01",                       // hex string; null for full-width fields
  "encoding": "NONE",                     // NONE | 2C | ISO-8859-1
  "endianness": "big",                    // big | little
  "physical_base_data_type": "A_UINT32",  // A_UINT32 | A_INT32 | A_FLOAT64 | A_UNICODE2STRING | A_BYTEFIELD
  "display_radix": 16,                    // 2 | 10 | 16; null for strings
  "precision": null,
  "units": { /* UnitInfo object */ },     // object, NOT a string — see §2.5
  "internal_constraint":  { /* Constraint */ },
  "physical_constraint":  { /* Constraint */ },
  "calculation_type": null,
  "compu_category": "IDENTICAL",          // IDENTICAL | LINEAR | TEXTTABLE
  "compu_scales": [ /* CompuScale[] */ ], // present when TEXTTABLE or piecewise-LINEAR
  "compu_default_value": "not defined",   // TEXTTABLE fallback label
  "compu_scale":  { /* LinearScale */ }   // present when single-piece LINEAR
}
```

##### `compu_category`

* `IDENTICAL` — return the raw value as-is.
* `LINEAR` — apply `compu_scale.formula`, an ASCII expression like
  `"(0.0 + (x * 0.03125)) / 1.0"`.  See §6 for the grammar.
* `TEXTTABLE` — match the raw value against `compu_scales` (each has
  inclusive `lower_limit` / `upper_limit` and a `long_name` label);
  fall back to `compu_default_value`.

##### Bit-field semantics

* `byte_position` + `bit_position` index into the response payload.
* `bit_position` is **LSB-first** within the assembled big-endian /
  little-endian word.  For sub-byte fields, that means
  `(byte >> bit_position) & ((1 << bit_length) - 1)`.
* `bit_mask` is a hex string applied to the post-shift raw value;
  usually redundant with `bit_length` but always honoured for safety.

##### Encoding `"2C"`

`"2C"` = two's complement.  Combined with
`coded_base_data_type == "A_INT32"` it tells the decoder to sign-extend.

### 2.5 UnitInfo

```jsonc
"units": {
  "long_name": "Parts Per Million",
  "long_name_id": "UNIT0136",
  "description": "<p>Pseudo-Einheit Parts Per Million</p>",
  "display_name": "ppm",
  "factor_si_to_unit": 1000000.0,
  "offset_si_to_unit": 0.0,
  "si_unit": { /* SI exponents — ignored at runtime */ }
}
```

Only `display_name` (or `long_name` as fallback) is surfaced to the
GUI.

### 2.6 Constraints

```jsonc
"internal_constraint": {
  "lower_limit": { "type": "CLOSED", "value": 0 },
  "upper_limit": { "type": "CLOSED", "value": 65535 },
  "scale_constraints": [
    {
      "lower_limit": { "type": "CLOSED", "value": 255 },
      "upper_limit": { "type": "CLOSED", "value": 255 },
      "validity": "NOT-AVAILABLE",
      "short_label": "not available",
      "description": null
    }
  ]
}
```

`Limit.type` is `CLOSED` (with numeric `value`) or `INFINITE`
(unbounded; `value` is null).

### 2.7 CompuScale (two shapes)

The same array stores both:

**TEXTTABLE entry:**
```jsonc
{
  "lower_limit": 0,
  "upper_limit": 0,
  "long_name": "not_active",
  "long_name_id": "MAS00112"
}
```

**Piecewise-LINEAR entry:**
```jsonc
{
  "coded_lower_limit":   { "type": "CLOSED", "value": 0 },
  "coded_upper_limit":   { "type": "CLOSED", "value": 32767 },
  "physical_lower_limit":{ "type": "CLOSED", "value": 0 },
  "physical_upper_limit":{ "type": "CLOSED", "value": 65535 },
  "formula": "(0.0 + (x * 1.0)) / 1.0"
}
```

Use `compu_category` on the parent DOP to pick which shape to read.
`mcd_db::model::CompuScale` makes all fields optional so a single
struct covers both.

### 2.8 JSON quirks (sanitiser required)

* `Infinity`, `-Infinity`, and `NaN` appear as bare unquoted tokens.
  serde_json rejects these by default.  `mwb::sanitise_python_floats`
  rewrites them to `null` byte-for-byte before parsing (preserves
  byte offsets for error messages).
* RESERVED parameters have a half-populated DOP that omits everything
  past `bit_length`.  Almost every `LeafDop` field is therefore
  `Option<...>` or `#[serde(default)]`.

---

## 3. DTCs (`DTCDOP_VAGUDS_EV_*.c`) — DTC tables

**Location:** `DTCs/<platform>/<BV>/DTCDOP_VAGUDS_<EV>.c`

One file per ECU variant.  The "DTCs no trans" sibling tree is the same
data without the `translated_description` field.

**Format:** pprint counted list.

```
(539) {
  [0] {
    trouble_code: 0xA6D
    dtc: 'P012300'
    level: 0x2
    raw_description: 'Throttle/Pedal Pos.Sensor A Circ.\nHigh Input'
    translated_description: '<?xml version="1.0" encoding="UTF-8"?><String>Throttle/Pedal Position Sensor/Switch &quot;A&quot;<BR/>Circuit High</String>'
  }
  [1] { ... }
  ...
}
```

Fields:

| Field | Type | Meaning |
|---|---|---|
| `trouble_code`             | hex u32 | MCD-internal index (NOT the UDS DTC code) |
| `dtc`                      | string  | SAE J2012 form, **7 chars**: `<letter><6 hex>` |
| `level`                    | hex u8  | Priority / severity in the database |
| `raw_description`          | string  | Untranslated description, `\n`-escaped |
| `translated_description`   | string  | Localised; sometimes wrapped in inline XML (`<String>...<BR/>...</String>`) |

The Rust loader is `mcd_db::dtcs::load_dtc_file`.

### Matching UDS responses back to this table

UDS service 0x19 sub-function 0x02 returns groups of 4 bytes per DTC:
`[DTC_hi, DTC_mid, DTC_lo, status]`.  Convert the 3-byte DTC to the SAE
J2012 string as documented in §7 and look it up in this table by `dtc`.

---

## 4. Patterns (`PAT_EV_*.c`) — ECU variant identification

**Location:** `Patterns/<platform>/<BV>/PAT_EV_<short>.c`

One file per ECU variant.  Tiny (a few dozen lines).

```
'EV_ECM00CSI01105E907309A_001' {
  name: 'ECM 00CSI 011 05E 907 309A'
  description: '<p>@@exchange-xml(...)</p>
    @@program_version("DMG1011V09C1670_M18E10")
    @@dataset("V3705CKM18E1001_RSWg.DCM")
    @@odx-basispaket("ECM_ODX-Basispaket_KW11_2017.pdx")
    @@basevariant("BV_EnginContrModul1UDS_002082.odx")
    @@xv("XV_ECMMEDC1710_018030.odx")
    @@ecu_type("HW MG1CS011-x.3 Rohling-MSG (05E907309A)")
    ...'
  matching_patterns (2) {
    [0] {
      odx_file_identifier: 'EV_ECM00CSI01105E907309A'
      odx_file_version: '001'
      subsystem_part_number: None
    }
    [1] {
      odx_file_identifier: 'EV_ECM00CSI05E907309A'
      odx_file_version: 'A01'
      subsystem_part_number: None
    }
  }
}
```

The Rust loader is `mcd_db::patterns::load_patterns_for_bv`.

### Variant detection at runtime

1. After opening an extended session, read DID `0xF19E` (ASAM/ODX File
   Identifier) and `0xF1A2` (ASAM/ODX File Version) from the ECU.
2. For each pattern in the BV's `Patterns/` directory, scan
   `matching_patterns` for a `(file_identifier, file_version)` tuple
   that matches.
3. The pattern's key (the top-level `'EV_..._NNN'`) is the short name
   of the ECU variant — use it to load `MWB_EV_<short>.json` for the
   live-data overlay and `DTCDOP_VAGUDS_<short>.c` for DTC descriptions.

`mcd_db::patterns::match_variant` does this and falls back to
identifier-only if the version doesn't match exactly — some ECUs report
a newer revision than what's in the database.

`BaseVariantIndex::find_ev_pids` / `find_ev_dtcs` are
**revision-tolerant**: they try an exact match first, then a prefix
match that strips a trailing `_NNN` revision suffix so a `_001` ECU
still resolves to a `_003` database file when that's all that's on
disk.

---

## 5. Adapts / Coding / FreezeFrame — same pprint shape

**Locations:**

* `Adapts/<platform>/<BV>/ADP_*.c` — adaptation parameters
* `Coding/<platform>/<BV>/VRC_*.c` — variant coding entries
* `FreezeFrame/<platform>/<BV>/FF_*.c` — freeze-frame data parameters

All three use the same pprint shape: top-level map of DID-keyed entries,
each containing a single STRUCTURE (parameters list).  Example
(`Coding/.../VRC_BV_EnginContrModul1UDS.c`):

```
0x0600: IDE00003 - VW Coding Value {
  did: 1536
  long_name: 'VW Coding Value'
  long_name_id: 'IDE00003'
  description: None
  byte_position: None
  bit_position: 0
  structure {
    type: 'STRUCTURE'
    long_name: 'VW Coding Value Textual 8 Bytes'
    description: None
    byte_size: 8
    parameters (36) {
      [0] {
        type: 'PARAMETER'
        long_name: 'Brand'
        long_name_id: 'MAS01065'
        ...
        bit_position: 0
        parameter_type: 'VALUE'
        default_value: None
        dop {
          type: 'DOP'
          coded_base_data_type: 'A_UINT32'
          diag_coded_type: 'STANDARD-LENGTH-TYPE'
          bit_length: 3
          bit_mask: bytearray(b'\x07')
          encoding: 'NONE'
          endianness: 'big'
          ...
          compu_category: 'TEXTTABLE'
          compu_scales (7) {
            [0] {
              lower_limit: 1
              upper_limit: 1
              long_name: 'Audi'
              long_name_id: 'MAS01066'
            }
            ...
          }
        }
      }
    }
  }
}

0x02B9: IDE03875 - Activating_start_stop_function {
  did: 697
  ...
}
```

Field semantics map 1:1 to the JSON DOP / Parameter / Structure schema
from §2 — the same `compu_category`, `bit_position`, etc.  Only the
serialisation is different.

These `.c` files are part of the **legacy** Python dump and are no longer
read by any code: the `mcd_db::pprint` / `pprint_model` parsers were
removed in the all-JSON migration (see `docs/mcd-extract.md`, Phase 7). At
runtime `mcd-db` reads the JSON / postcard data set; `mcd-extract` builds
that data set straight from the raw MCD pools (`mcd-objects`), not from
this dump. The grammar below is retained only as a historical reference
for the shape of that legacy dump.

---

## 6. pprint grammar (legacy Python dump — no longer parsed)

Line-oriented Python `repr` dump.  Single-line scalars only — strings
never span input lines (`\n` is escaped inside the literal).  Documented
here for reference; the Rust parser that consumed it has been removed (see
§5).

### Tokens

| Form | Decodes to |
|---|---|
| `None`                          | `Scalar::None` |
| `True` / `False`                | `Scalar::Bool` |
| `123`, `-7`                     | `Scalar::Int` |
| `0xABCD`                        | `Scalar::UInt` |
| `1.5`, `-3.4e+38`               | `Scalar::Float` |
| `'foo bar'`                     | `Scalar::Str` (Python single-quoted, supports `\n \t \r \\ \' \" \xNN`) |
| `bytearray(b'\x00\x01\xFF')`    | `Scalar::Bytes` |
| anything else                   | `Scalar::Other` (preserved verbatim) |

### Productions

```
document         := banner-line* outer-form
outer-form       := count-block | dict-entry+ | "}"  -- empty doc
count-block      := '(' N ')' '{' (indexed-entry)* '}'   -- → Node::List
indexed-entry    := '[' i ']' '{' field* '}'
dict-entry       := heading '{' field* '}'               -- → Node::Map
heading          := <any text up to the trailing '{'>     (may be quoted)
field            := key ':' value EOL
                  | key '{' field* '}'
                  | key '(' N ')' '{' (indexed-entry|field)* '}'
                  | key ':' EOL '{' field* '}'           -- "key:" alone then '{'
key              := <text>, no leading `'` or `[` or `(`
value            := token  | None  | True  | False  | 'string' | bytearray(...)
```

* A `(N) {` block is **counted** — the `N` is a sanity check the parser
  ignores; the `}` is the actual terminator.
* Inside any `{ ... }` body, if **any** `[i] {` appears, the entire
  body is promoted to `Node::List` (stray key/value pairs at the same
  indent are dropped).  This matches the observed convention where
  counted lists never mix scalars with their items.
* Banner lines at the very top of a file (`Base Variant`,
  `ECU Shared Data`, etc.) carry no `{`, no `:`, no `[`, no `(` and
  are skipped silently.
* Lines starting with `#` (e.g. `#OBJECT_TYPE: 'MCD_DB_PARAMETER'`)
  parse as normal key/value pairs — the `#` is just part of the key.

### Linear formula grammar (used in compu methods)

Accepted shapes:

```
(<A> + (x * <B>)) / <C>
(<A> + (x * <B>)) / 1.0          → omit denominator
 <A> + x * <B>
 <A> + <B> * x
 x * <B>                         → A = 0
 x                               → A = 0, B = 1
 <const>                         → no `x` ⇒ constant
```

`<A>`, `<B>`, `<C>` are floating-point literals.  Implementation is
`mcd_db::codec::apply_linear_formula`.

Top-level operator splitting honours paren depth, so
`((a + b) / c) / d` parses as expected.  See the unit tests in `codec.rs`.

---

## 7. UDS DTC encoding (`format_dtc` in `mcd-diag-gui`)

The MCD DTC table keys entries by **SAE J2012 string** (`"P012300"`),
but UDS returns a **24-bit DTC** in three raw bytes.  Conversion:

* byte 0 bits 7-6 = letter code:
  * `00` = `P` (Powertrain)
  * `01` = `C` (Chassis)
  * `10` = `B` (Body)
  * `11` = `U` (Network)
* Remaining 22 bits render as 6 hex digits (zero-padded).

```rust
let letter = ['P', 'C', 'B', 'U'][((code >> 22) & 0b11) as usize];
format!("{letter}{:06X}", code & 0x3FFFFF)
```

Examples:

| 24-bit code | DTC string |
|---|---|
| `0x012300` | `P012300` |
| `0x502500` | `C102500` |
| `0x838A12` | `B038A12` |
| `0xC41500` | `U041500` |

UDS service 0x19 sub-function 0x02 (ReportDTCByStatusMask) returns:

```
0x59 0x02 <availability-mask> [<DTC_hi> <DTC_mid> <DTC_lo> <status>]...
```

where status is the per-DTC status byte (bit field — bit 0 =
testFailed, bit 1 = testFailedThisOpCycle, etc.). The bits the GUI
surfaces (`dtc_status_label` / `DtcFilter` in `mcd-diag-gui`): bit 0
`testFailed`, bit 2 `pendingDTC`, bit 3 `confirmedDTC`, bit 7
`warningIndicatorRequested` (MIL).

### Freeze-frame extended data (`0x19 0x06`)

`reportDTCExtDataRecordByDTCNumber` is requested as
`0x19 0x06 <DTC_hi> <DTC_mid> <DTC_lo> 0xFF` (record `0xFF` = all
records). The positive-response payload, after the SID + sub-function,
is:

```
[3-byte DTC][1-byte status]
{ [1-byte record_id] [N-byte record payload] }*
```

Each `record_id`'s byte size `N` comes from the EV's `FF_*.c` catalog
(a fixed `byte_size`, or consume-to-end-of-PDU when it is absent).
`decode_freeze_frame_payload` in `mcd-diag-gui` slices the stream
accordingly; an unknown `record_id` stops the walk, since its length is
needed to skip past it.

---

## 8. CAN addressing (`routing.rs`)

The MWB JSON does **not** carry the CAN IDs used to talk to each ECU
— those live in the per-BV ODX inside `Projects/<platform>/0.0.0@<bv>.bv.c`.

These pprint files are huge (the ECM BV is 2.5 GB / 89 M lines), but
the relevant COMPARAM block sits at a deterministic point near the top
and only takes ~100 ms to find with an **early-exit line scanner**
(release build, hot cache).  `mcd_db::routing::load_can_addresses`
streams the file with a 64 KB `BufReader` and stops as soon as it has
both addresses.  `RoutingCache` memoises the result per `(platform, bv)`
for the rest of the process lifetime.

### Pre-extracted routing table (`Routing/<platform>/routing.json`)

The CAN IDs are the **only** thing the GUI reads from `Projects/` at
runtime, so the multi-GB `Projects/` tree need not ship.  The
`extract-routing` tool (feature `extractor`) scans every BV once and
emits a compact per-platform `Routing/<platform>/routing.json`:

```jsonc
{
  "platform": "VW37X",
  "addresses": {
    "BV_EnginContrModul1UDS": { "tx": "0x7E0", "rx": "0x7E8" },
    "BV_GatewUDS":            { "tx": "0x710", "rx": "0x77A" }
  }
}
```

`RoutingCache::get` resolves a BV in this order: (1) the extracted
`routing.json`, if present; (2) a live `Projects/` scan; (3)
[`ECM_DEFAULTS`].  A data set shipped with `Routing/` but without
`Projects/` resolves entirely from step 1; a full MCD dump with no
`Routing/` falls through to step 2 unchanged.

### COMPARAM shape (in `Projects/<platform>/0.0.0@<bv>.bv.c`)

```text
[0] {
  #OBJECT_TYPE: 'MCD_DB_PROTOCOL_PARAMETER'
  description: '<p>CAN ID used for a physical address transmit</p>'
  long_name: 'CP_CanPhysReqId'
  short_name: 'CP_CanPhysReqId'
  ...
  default_mcd_value {
    data_type: 'eA_UINT32'
    value: 0x7E0
  }
  ...
  protocol_short_name: 'PR_UDSOnCAN'
}
[1] {
  long_name: 'CP_CanPhysReqId'         # same value, different protocol variant
  ...
  default_mcd_value { value: 0x7E0 }
  protocol_short_name: 'PR_VWOBDOnCAN'
}
[2] {
  description: '<p>Received USDT CAN ID from an ECU</p>'
  long_name: 'CP_CanRespUSDTId'
  ...
  default_mcd_value {
    data_type: 'eA_UINT32'
    value: 0x7E8
  }
  ...
}
```

The scanner accepts the **first** value for each ComParam — duplicates
for `PR_UDSOnCAN` / `PR_VWOBDOnCAN` / `PR_KW1281OnCAN` etc. all carry
the same default address.

### 29-bit IDs

A number of MQB ECUs use 29-bit extended CAN IDs (light controllers,
battery junction, sunroof, multi-modul, etc.) — txid `0x17FC<low>`,
rxid `0x17FE<low>`.  `automotive::can::Identifier::from(u32)` classifies
anything above `0x7FF` as `Extended`, so the routing layer doesn't need
extra logic.

### Observed VW37X addressing (full sweep)

Sample (all 59 BVs from `cargo test -p mcd-db --test real_data
--ignored routing_resolves_every_bv`):

| BV | tx | rx |
|---|---|---|
| `BV_EnginContrModul1UDS` (ECM)     | `0x7E0`     | `0x7E8` |
| `BV_TransContrModulUDS` (TCM)      | `0x7E1`     | `0x7E9` |
| `BV_BatteEnergContrModulUDS`       | `0x7E5`     | `0x7ED` |
| `BV_DriveMotorContrModulUDS`       | `0x7E6`     | `0x7EE` |
| `BV_GatewUDS`                      | `0x710`     | `0x77A` |
| `BV_Brake1UDS`                     | `0x713`     | `0x77D` |
| `BV_DashBoardUDS`                  | `0x714`     | `0x77E` |
| `BV_AirCondiUDS`                   | `0x746`     | `0x7B0` |
| `BV_BatteJunctBoxUDS`              | `0x17FC16D0` | `0x17FE16D0` |
| `BV_LightContrLeft2UDS`            | `0x17FC0096` | `0x17FE0096` |
| ... 49 more ...                    |             |          |

Slowest scan in the sweep: 911 ms (release build) for one of the cold
larger BVs.  Most finish in 100–500 ms cold, <50 ms hot.  Plenty fast
for an on-connect cache miss.

---

## 9. Basic Settings (`BasicSettings/<platform>/<bv>/BS_<ev>.json`)

UDS Basic Settings are routine-control sequences (service `0x31`):

```
Start    → 0x31 0x01 <RID hi> <RID lo> [option_record]
Stop     → 0x31 0x02 <RID hi> <RID lo>
Results  → 0x31 0x03 <RID hi> <RID lo>          → status payload
```

The on-disk catalog lives at
`<mcd_root>/BasicSettings/<platform>/<bv>/BS_<ev>.json`, one file per
ECU variant + one `BS_BV_<bv>.json` for the BV-level master list.  The
catalog is **not** in the original MCD dump — it's emitted by the
one-shot `extract-basic-settings` tool (`just extract-basic-settings`),
which mines the per-BV ODX project file.

### Output shape

```jsonc
{
  "ev_short_name": "EV_BrakeBoostBoschMQBOMG_005",
  "long_name": "Routine Control Basic Settings",
  "source_project_path": ".../Projects/VW37X/0.0.0@BV_BrakeBoostUDS.bv.c",
  "routines": [
    {
      "name": "Reset of all adaptions",
      "rid": 870,                                // 0x0366
      "long_name": "Routine Status Record: routine result",
      "request": {                               // 0x31 0x01 option record
        "long_name": "STRUCTURE Reset of all adaptation",
        "byte_size": 0,
        "parameters": [ /* Parameter[] */ ]
      },
      "result": {                                // 0x31 0x03 response payload
        "long_name": "Routine Status Record: routine result",
        "byte_size": 3,
        "parameters": [
          { "long_name": "Routine Results", "byte_position": 0, "dop": { /* TEXTTABLE */ } },
          { "long_name": "Routine Status",  "byte_position": 1, "dop": { /* TEXTTABLE */ } }
        ]
      }
    }
  ]
}
```

`Structure` / `Parameter` / `Dop` shapes are identical to those used by
`PIDs/<...>/MWB_*.json` so `mcd_db::codec::decode_structure_into`
runs on the `result` payload unchanged.  `default_value` on a parameter
captures the magic constant for `eCODED_CONST` (eg. `0x400000` "reset
all" trigger).

### Source-side schema (in `Projects/<platform>/0.0.0@<bv>.bv.c`)

Per ECU variant, three coordinated objects:

* `DOP_<EV>_DOP_TEXTTABLERoutiContrBasicSetti` — `compu_method.compu_category = 'eTEXTTAB'`
  with each scale carrying `compu_const.value` = routine name and
  `compu_const_as_coded_value.value` = 16-bit RID.
* `TB_<EV>_TAB_RoutiContrBasicSetti` — table mapping each routine name
  to a `TBP_<EV>_TAB_RoutiContrBasicSetti.TABROW_<key>` table parameter.
  Each row's `parameter.db_object_ref.object_id` points at a
  `DOP_<EV>_STRUC_RecorDataRoutiStartRouti<key>` request structure.
* `TB_<EV>_TAB_RoutiStatuRecorRequeRoutiResulBasicSetti` — same shape,
  rows point to `DOP_<EV>_STRUC_RoutiStatuRecorRoutiResul<key>` result
  structures.

Sub-DOPs referenced by the STRUCs (`DOP_TEXTTABLERoutiStatu` for the
universal "Routine Active / Inactive / Stopped" status, scaling DOPs,
units) live in **shared** `Projects/<platform>/*.sd.c` libraries.  They
appear as `db_object_ref { object_id: 'DOP_TEXTTABLERoutiStatu', pool_id: None }`
— the `object_id` is a **short name**, not a full top-level name, so
the resolver does a suffix match against captured shared chunks.

### Extractor strategy (`src/bin/extract_basic_settings.rs`)

1. **Index shared libraries** once per platform: stream every `.sd.c`
   file in `Projects/<platform>/` and capture any top-level object whose
   name starts with `DOP_`, `UNIT_`, or `IC_`.  ~50 k chunks indexed,
   ~1.5 s.
2. **Pass 1** — stream the BV's `.bv.c` file, capturing every top-level
   object whose name matches a Basic Settings pattern (see `classify()`).
3. **Iterative ref-resolve passes** — re-scan the BV file to capture any
   object whose name appears as a `db_object_ref.object_id` inside an
   already-captured chunk.  Repeat until the reference graph closes
   (typically 2–3 iterations).
4. **Build JSON** — for each EV's text-table (one per ECU variant),
   walk its compu scales to get `(name, rid)` pairs, look up the
   matching request/result STRUC chunks, translate the MCD schema
   (`mcd_parameter_type: 'eVALUE'`, `compu_category: 'eTEXTTAB'`, etc.)
   to the MWB-style schema used by `model.rs`, resolve sub-DOPs against
   the captured + shared chunk maps, and write `BS_<ev>.json`.

### Performance

Full VW37X sweep:
* Total wall-clock: ~80 seconds for 53 BVs / 1071 JSON files.
* Slowest single BV: ECM (`BV_EnginContrModul1UDS`) — 30 s for its
  2.5 GB project file with 780 ECU variants.
* Most BVs finish in <1 s.

### Quirks

* Some BVs (`BV_LightContrLeftUDS`, `BV_OperaUDS`, `BV_TVTunerUDS`)
  define no Basic Settings — the extractor logs `extracted evs=0` and
  doesn't write any JSON for them.
* The BV-level catalog (`BS_BV_<bv>.json`) holds the **full RID
  table** for the BV but most of its entries have `request: null,
  result: null` — the schemas live in the per-EV files.  Consumers
  should merge: load the BV file for the routine list, then overlay
  the matching EV file for actual request/result schemas.
* The `eCODED_CONST` parameter type in the source schema means
  "ECU expects exactly these bytes" — surfaced as `parameter_type:
  "CODED-CONST"` with `default_value` carrying the bytes.  When
  building a Start-Routine request, the GUI should send this default
  value verbatim, not prompt the user.

---

## 10. Useful DIDs across all VW/Audi ECUs

Defined in `mqb_modules::DATA_RECORDS`.  Most-useful for identification:

| DID    | Purpose |
|--------|---------|
| `0xF190` | VIN (string) |
| `0xF19E` | ASAM/ODX File Identifier — feeds variant detection |
| `0xF1A2` | ASAM/ODX File Version — feeds variant detection |
| `0xF187` | VW Spare Part Number |
| `0xF189` | VW Application Software Version Number |
| `0xF191` | VW ECU Hardware Number |
| `0xF1A3` | VW ECU Hardware Version Number |
| `0xF197` | VW System Name Or Engine Type |
| `0xF1AD` | Engine Code Letters |
| `0xF1A5` | Coding Fingerprint |
| `0xF18C` | ECU Serial Number |
| `0xF17C` | VW FAZIT Identification String |
| `0x0600` | VW Coding Value (decoded by Coding/`VRC_*.c`) |
| `0xF442` | Control Module Voltage |

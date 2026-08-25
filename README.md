# mcd-diag-rs

https://github.com/user-attachments/assets/19e4f152-b649-4952-9e5e-65eed6a458b1

## Goals

This project is:

* A pipeline which transforms ASAM-MCD Diagnostics databases in the format encoded by various VW tools (ODIS, iDEX) into both readable JSON and a "Postcard" serialization (Postcard is a Rust binary serializer, think like Protobufs).
* A GUI tool, currently for UDS ECUs only, which uses the transformed data to perform diagnostic operations.

## Credits

Most credit for this project goes to https://github.com/kartoffelpflanze/ODIS-project-explorer on which the VW MCD format deserialization is based. Please read that project's documentation for more information on reverse engineering this format.

The UDS side is handled by the `automotive` crate.

There is no affiliation between this project and VW AG.

## Usage

Download binary releases from GitHub or build them; to build them you will need a working Rust toolchain and `just`; just run `just dist` to build the release artifacts.

Use `mcd-pack-gui` against an MCD `Projects` folder to generate the Postcard and (optional) JSON ZIP files consumed by the UI. Feel free to prune the projects down to just the vehicles you are interested in to speed things up and reduce file size.

I cannot assist you in finding MCD Projects files; while they are likely protected in some places by right-to-repair and interoperability laws, in some places they are considered proprietary information and you will have to find them on your own. When you're in the right place, you'll find a large tree of directories named by Project Name (ie VW37X) containing lots of `.bv` and `.bv.key` files. All issues pertaining to acquiring these files will be closed without comment.

Once this process is complete, run `mcd-diag-gui`, select the produced ZIP file (it will auto-select if you place it in the same directory), a CAN interface, a Project, and a control module, and hit Connect!

Connecting to the Gateway also gets you an Installation List tab, which reads the gateway's node tables and lists what control modules the car thinks is installed.

Supported interfaces:

* Panda
* J2534 on Windows
* SocketCAN on Linux
* DoIP (Diagnostics over IP) over Ethernet

Both x86 and x86-64 binaries are provided for Windows; the binary must match the compile type of your J2534 DLL (most legacy devices are x86, many newer devices are x86-64). The application itself should guie you through this process.

Supported vehicles:

* All VW AG vehicles which use UDS on CAN should be supported. This has been tested against VW37/AU37 (8V / 5G MQB platform - Mk7 Golf variants, 8V S3, etc.), but by and large anything from ~2015-2021 should be supported.
* TP2.0 (VW's "KWP2000 on CAN" transport, used by many PQ-platform / pre-Mk6 modules) is **experimentally supported**: the GUI talks to any TP2.0 module that exposes the UDS-compatible service set and has a UDS sibling in the MCD data. K-Line (ancient) and CAN-FD (very new) are still not supported, but wouldn't be too difficult to add via the upstream `automotive` crate.
* DoIP (Diagnostics over IP, ISO 13400-2) is also **experimentally supported**.
* There is no notion of SFD or certificate login at this time, so a lot of functionality on most ~2022+ vehicles won't work correctly.

## Roadmap

* Add support for J2534 on Linux / OSX (this sounds ridiculous, but it's a thing - there are open-source J2534 drivers for devices like OpenPort which expose the J2534 interface). This is mostly just a small patch to the `automotive` crate and a little bit of testing.
* Finish TP2.0: test it and figure out what is going on with modules with no data in the pool
* Add support for SFD certificate exchange; we don't have a client token or the server API, but there are ways to acquire these tokens and we could support pasting one in if you come about it.
* Generalize and port ODX re-flashing across from `mqb-flash-rs` to support reflashing modules generically from FRF/ODX.
* Add CSV logging and graph visualizations for logging; this will likely be a standalone tool which also supports various ECU-patched RAM logging formats.

## More Information / How It Works

Most European (and increasingly, global) auto manufacturers build systems based on an architecture called AutoSAR using standards provided by a group called ASAM. One of the ASAM standards is called ASAM-MCD (Measurement, Calibration, Diagnostics) and defines an outrageously complex layered system of resources and interlinked references by which services, unit conversions, and measurements can be defined. These files are provided by component vendors to the vehicle OEMs as ODX layers, which represent these definitions as XML. They are then stored in a ZIP file which usually has the extension "PDX" - you can sometimes find them online if you are interested in seeing the source.

These definitions are used to field-diagnose vehicles using dealership tools. They represent the "proprietary PIDs" which are used by tools connected over the OBD port alongside the "standardized" subset of OBD-II emissions diagnostics.

To construct their dealership diagnostic tooling, VW, specifically, compile these source PDX files / ODX layers and convert them from XML into a proprietary database format based on an indexed database system called PBL, as well as generic compressed, hashed string pools, using a tool called iDEX, and ship these diagnostic databases with their dealership tools, which then use them to diagnose vehicles, using a tool called ODIS. Other manufacturers use similar toolchains but with different implementation details.

This tool is able to "decompile" the compiled MCD data pools from their database representation into a more convenient intermediate form. Instead of going back to the extremely complex layered XML-hell ODX format, we instead "flatten" the data into a simple JSON schema defined in the `mcd-schema` and `mcd-db` crates, which keeps all of the information needed for a specific action together with the action itself (ie - instead of traversing through 6-7 layers to construct a Measurement Value, our JSON format just has a flat representation of the UDS ID, conversion formulas, and names).

Many readers may notice notice upon running the application or viewing the produced JSON that the names of things here look the same as those in other aftermarket diagnostic tools; it's unclear to me whether diagnostic vendors perform the same decompilation process or have contracts or agreements which give them the source data / ODX tree, but regardless, it does indeed all come from the same source: the manufacturer.

At the communication layer, the project uses the `automotive` crate. It accesses a CAN adapter: Panda, SocketCAN, or J2534, which is an SAE standard for Windows-compatible diagnostic tools which specifies a standard DLL interface. The CAN adapter then connects over the standard OBD port pins 6 and 14 to communicate with the Gateway over UDS on CAN, which encapsulates standard diagnostic messages over a framing protocol called ISO-TP and produces CAN frames. The Gateway routes UDS messages to their target modules. Diagnostics on VW uses mostly UDS LocalIdentifier ($22) for Measurement Blocks, Remote Routine ($31) for Basic Settings, Input/Output Control for Output Tests, and WriteLocalIdentifier for Adaptations. Some Input/Output and Basic Settings routines are protected by a very simple additive seed/key scheme involving a numeric PIN code; these can be found through the reverse engineering efforts of others (often simple brute force) by Googling. This mechanism was likely never intended as a cybersecurity tool but rather to protect technicians from accidentally performing destructive actions (airbag resets, etc.) without proper qualification and intent.

## Architecture / Follow the Code

### Front-End

The front-end is an `iced` GUI; iced is a functional-reactive Rust GUI framework which resembles Elm and is used in a lot of modern Rust projects, most notably System76 Pop!OS. Source for the front-end can be found in the `mqb-diag-gui` crate.

### Mid-End (serialized diagnostic data)

The diagnostic data is flattened and transformed into JSON and Postcard (think Protobufs but more efficient) representations for consumption by the app.

The schema and reader for the transformed diagnostic data can be found in `mcd-db` and `mcd-schema`.

If you'd like to use this data in another project, I recommend simply generating some JSON and looking at it; it's very straightforward and should get you going quickly.

### Back-End (transformation from MCD database to JSON/Postcard)

`mcd-extract` drives `mcd-objects`, which uses `mcd-pbl` and `mcd-strings` to read the internal pool data formats and then deserializes them.

`mcd-pack-gui` and `mcd-cli` provide front-ends to the extraction process.

## License

3-clause BSD, see LICENSE.md.

## AI Use

This project was, in some sense, "vibe coded;" Claude wrote almost all of the code. However, I have hand-reviewed and fixed the code where I found it confusing or frustrating; this is not a fully "slop" project, and this document is entirely my own.

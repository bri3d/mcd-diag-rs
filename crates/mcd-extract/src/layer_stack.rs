//! Layer-stack resolution of MCD diagnostic services (ODX inheritance).
//!
//! A layer's effective service set is its own `diag_com_refs` plus, per entry
//! of `parent_layers_vector`, that parent's *effective* set minus the names
//! listed against it in `not_inherited_diag_coms_map`. Nearer layers win;
//! among parents, the earlier one wins.

use std::collections::BTreeSet;

use mcd_objects::Value;

use crate::project::Project;
use crate::traverse::{field, LAYER_DATA};

/// One service reachable from a layer.
pub struct ResolvedService {
    /// `diag_com_refs` map key — the MCD service short name.
    pub short_name: String,
    /// MCD semantic tag (`FAULTCLEAR`, `FAULTREAD`, …); empty when untagged.
    pub semantic: String,
    /// The entry's `attrib_obj_ref`.
    pub reference: Value,
    /// Pool id of the layer that declared it.
    pub source_layer: String,
}

/// Every service `layer` (identified by `pool_id`) effectively implements.
pub fn resolve_services(project: &Project, layer: &Value, pool_id: &str) -> Vec<ResolvedService> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    collect(
        project,
        layer,
        pool_id,
        &mut out,
        &mut seen,
        &mut BTreeSet::new(),
    );
    out
}

fn collect(
    project: &Project,
    layer: &Value,
    pool_id: &str,
    out: &mut Vec<ResolvedService>,
    seen: &mut BTreeSet<String>,
    on_path: &mut BTreeSet<String>,
) {
    if !on_path.insert(pool_id.to_string()) {
        return; // cycle guard
    }
    for entry in list(layer, "diag_com_refs") {
        let Some(name) = field(entry, "map_key").and_then(Value::as_str) else {
            continue;
        };
        let Some(reference) = field(entry, "reference").and_then(|r| field(r, "attrib_obj_ref"))
        else {
            continue;
        };
        if seen.insert(name.to_string()) {
            out.push(ResolvedService {
                short_name: name.to_string(),
                semantic: semantic_of(reference).unwrap_or_default(),
                reference: reference.clone(),
                source_layer: pool_id.to_string(),
            });
        }
    }
    for parent in list(layer, "parent_layers_vector") {
        let Some(parent_id) = parent.as_str() else {
            continue;
        };
        let Ok(parent_layer) = project.load_object_by_id(parent_id, LAYER_DATA) else {
            continue;
        };
        // Resolved in isolation: blocking applies to everything the parent
        // inherits, not only to what it declares itself.
        let mut inherited = Vec::new();
        collect(
            project,
            &parent_layer,
            parent_id,
            &mut inherited,
            &mut BTreeSet::new(),
            on_path,
        );
        let blocked = not_inherited(layer, parent_id);
        for service in inherited {
            if !blocked.contains(&service.short_name) && seen.insert(service.short_name.clone()) {
                out.push(service);
            }
        }
    }
    on_path.remove(pool_id);
}

/// Service short names this layer refuses to inherit from `parent_id`.
fn not_inherited(layer: &Value, parent_id: &str) -> BTreeSet<String> {
    list(layer, "not_inherited_diag_coms_map")
        .iter()
        .find(|e| field(e, "map_key").and_then(Value::as_str) == Some(parent_id))
        .map(|e| {
            list(e, "strings")
                .iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The semantic tag, first entry of the `attrib_obj_ref` string list.
fn semantic_of(reference: &Value) -> Option<String> {
    list(reference, "strings")
        .first()?
        .as_str()
        .map(str::to_string)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    field(v, key).and_then(Value::as_list).unwrap_or(&[])
}

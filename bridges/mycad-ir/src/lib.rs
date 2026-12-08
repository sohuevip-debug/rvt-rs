//! Isolated bridge from rvt-rs's IFC-oriented recovered model to MYcad IR.
//!
//! This is not a native Revit object-model adapter. It preserves the recovery
//! boundary and source diagnostics exposed by rvt-rs.

use std::collections::BTreeMap;

use mycad_ir::rvt::{
    RvtGeometryRecord, RvtMaterialRecord, RvtNodeKind, RvtNodeRecord,
    RvtAdapter, RvtNormalizedDocument, RvtPlacementRecord, RvtPropertyRecord, RvtPropertyValue,
    RvtRelationshipEndpoint, RvtRelationshipRecord, RvtRelationshipTarget,
    RvtMaterialCompositionEntry, RvtMaterialCompositionKind, RvtMaterialCompositionOwner,
    RvtMaterialCompositionRecord,
};
use mycad_ir::{Transform, UnitSystem};
use mycad_ir::relationships::{RelationshipDirectionality, RelationshipKind};
use rvt::ifc::entities::{BrepTriangle, IfcEntity, PropertySet, PropertyValue, SolidShape};
use rvt::ifc::{ExportOptions, ExportResult, ExportRun, IfcModel};

/// Converts the complete export pipeline result into the parser-neutral DTO.
///
/// Prefer this entry point for production imports: unlike a bare IfcModel,
/// ExportRun also carries unread-stream and step-note diagnostics.
pub fn convert_export_run(
    result: &ExportRun,
    file_name: impl Into<String>,
    source_path: Option<String>,
    source_version: Option<String>,
) -> RvtNormalizedDocument {
    let mut document = convert_ifc_model(
        &result.model,
        file_name,
        source_path,
        source_version,
    );
    if let Ok(json) = serde_json::to_string(&result.diagnostics) {
        document.parser_diagnostics.push(format!("rvt-rs ExportDiagnostics: {json}"));
    } else {
        document.parser_diagnostics.push(
            "rvt-rs ExportDiagnostics could not be serialized; structured diagnostics unavailable".into(),
        );
    }
    for note in &result.notes {
        document.parser_diagnostics.push(format!("rvt-rs export note: {note}"));
    }
    for unread in &result.unread {
        document.parser_diagnostics.push(format!("rvt-rs unread stream: {unread}"));
    }
    document
}
/// Converts an rvt-rs export result into the parser-neutral MYcad RVT DTO.
///
/// The IFC model is an exporter recovery product, not the native Revit database
/// graph. Diagnostics are copied into the DTO so downstream imports can
/// distinguish recovered content from omitted or approximated source content.
pub fn convert_export_result(
    result: &ExportResult,
    file_name: impl Into<String>,
    source_path: Option<String>,
    source_version: Option<String>,
) -> RvtNormalizedDocument {
    let mut document = convert_ifc_model(
        &result.model,
        file_name,
        source_path,
        source_version,
    );
    if let Ok(json) = serde_json::to_string(&result.diagnostics) {
        document.parser_diagnostics.push(format!("rvt-rs ExportDiagnostics: {json}"));
    } else {
        document.parser_diagnostics.push(
            "rvt-rs ExportDiagnostics could not be serialized; structured diagnostics unavailable".into(),
        );
    }
    document
}

/// Converts the public IFC-oriented recovery model without invoking the IFC
/// writer. Geometry remains in Revit internal feet and local shape coordinates.
pub fn convert_ifc_model(
    model: &IfcModel,
    file_name: impl Into<String>,
    source_path: Option<String>,
    source_version: Option<String>,
) -> RvtNormalizedDocument {
    let file_name = file_name.into();
    let source_version = source_version.or_else(|| model.global_ids.revit_version.map(|value| value.to_string()));
    let mut nodes = Vec::new();
    let mut geometries = Vec::new();
    let mut placements = Vec::new();
    let materials = model.materials.iter().map(convert_material).collect::<Vec<_>>();
    let mut parser_diagnostics = vec![format!(
        "rvt-rs IFC recovery model: {} entities, {} storeys, {} materials, {} representation maps; not a native Revit object graph",
        model.entities.len(), model.building_storeys.len(), model.materials.len(), model.representation_maps.len()
    )];

    let project_name = model.project_name.clone();
    let mut project_properties = Vec::new();
    if let Some(description) = &model.description {
        project_properties.push(RvtPropertyRecord {
            set_name: Some("rvt-rs.document".into()),
            name: "description".into(),
            value: RvtPropertyValue::String(description.clone()),
        });
    }
    if let Some(document_guid) = &model.global_ids.document {
        project_properties.push(RvtPropertyRecord {
            set_name: Some("rvt-rs.identity".into()),
            name: "document_guid".into(),
            value: RvtPropertyValue::String(document_guid.clone()),
        });
    }
    if let Some(revit_version) = model.global_ids.revit_version {
        project_properties.push(RvtPropertyRecord {
            set_name: Some("rvt-rs.identity".into()),
            name: "revit_version".into(),
            value: RvtPropertyValue::Unsigned(revit_version as u64),
        });
    }

    // Preserve source relationship entities that have no dedicated typed
    // relation carrier in cad-IR yet. Their entity indices and complete tagged
    // records remain available for a future typed mapping pass.
    let source_relationships = model.entities.iter().enumerate().filter_map(|(entity_index, entity)| {
        let is_relationship = matches!(
            entity,
            IfcEntity::Aggregate { .. }
                | IfcEntity::PortConnection { .. }
                | IfcEntity::Port { .. }
                | IfcEntity::System { .. }
                | IfcEntity::VoidOpening { .. }
                | IfcEntity::WallProfileOpening { .. }
                | IfcEntity::SpaceContainment { .. }
                | IfcEntity::HostedCutOpening { .. }
                | IfcEntity::WallCutOpening { .. }
                | IfcEntity::WallProfilePocket { .. }
                | IfcEntity::CutterOpeningSet { .. }
        );
        is_relationship.then(|| serde_json::json!({
            "entity_index": entity_index,
            "record": entity,
        }))
    }).collect::<Vec<_>>();

    // Keep document-level IFC/recovery metadata that has no dedicated IR
    // field. This is source preservation only: these records are not promoted
    // into typed IR relationships or treated as geometric definitions.
    let source_model_metadata = serde_json::json!({
        "source_relationships": source_relationships,
        "classifications": model.classifications,
        "units": model.units,
        "material_constituent_sets": model.material_constituent_sets,
        "type_entity_sets": model.type_entity_sets,
        "framing_members": model.framing_members,
        "sketched_runs": model.sketched_runs,
        "stairs_without_flights": model.stairs_without_flights,
        "wall_cut_openings_left_out": model.wall_cut_openings_left_out,
        "wall_end_reads_unmarked": model.wall_end_reads_unmarked,
        "wall_profile_height_checks": model.wall_profile_height_checks,
        "port_joins_left_out": model.port_joins_left_out,
        "container_ramps": model.container_ramps,
        "ramp_flight_widths": model.ramp_flight_widths,
        "part_materials": model.part_materials,
        "site_reference": model.site_reference,
    });
    if let Ok(payload) = serde_json::to_string(&source_model_metadata) {
        project_properties.push(RvtPropertyRecord {
            set_name: Some("rvt-rs.document".into()),
            name: "source_model_metadata_json".into(),
            value: RvtPropertyValue::String(payload),
        });
    }

    nodes.push(RvtNodeRecord {
        element_id: None,
        global_id: model.global_ids.project.clone(),
        name: project_name.clone().unwrap_or_else(|| "Revit Project".into()),
        kind: RvtNodeKind::Project,
        parent_index: None,
        definition_index: None,
        transform: Transform::IDENTITY,
        ifc_type: Some("IfcProject".into()),
        predefined_type: None,
        properties: project_properties,
    });
    let project_index = 0usize;

    // Preserve the recovered spatial containers as actual IR hierarchy nodes
    // when rvt-rs has their source GlobalIds. The parser does not currently
    // expose display names for these two containers, so use explicit neutral
    // labels rather than deriving names from the project or storeys.
    let site_index = model.global_ids.site.as_ref().map(|global_id| {
        let index = nodes.len();
        nodes.push(RvtNodeRecord {
            element_id: None,
            global_id: Some(global_id.clone()),
            name: "Site".into(),
            kind: RvtNodeKind::Site,
            parent_index: Some(project_index),
            definition_index: None,
            transform: Transform::IDENTITY,
            ifc_type: Some("IfcSite".into()),
            predefined_type: None,
            properties: Vec::new(),
        });
        index
    });
    let building_index = model.global_ids.building.as_ref().map(|global_id| {
        let index = nodes.len();
        nodes.push(RvtNodeRecord {
            element_id: None,
            global_id: Some(global_id.clone()),
            name: "Building".into(),
            kind: RvtNodeKind::Building,
            parent_index: Some(site_index.unwrap_or(project_index)),
            definition_index: None,
            transform: Transform::IDENTITY,
            ifc_type: Some("IfcBuilding".into()),
            predefined_type: None,
            properties: Vec::new(),
        });
        index
    });

    // Storey elevation is retained as a property, not as a parent transform:
    // element locations below are already in project coordinates.
    let mut storey_nodes = Vec::with_capacity(model.building_storeys.len());
    for (index, storey) in model.building_storeys.iter().enumerate() {
        let node_index = nodes.len();
        storey_nodes.push(node_index);
        nodes.push(RvtNodeRecord {
            element_id: None,
            global_id: model.global_ids.storeys.get(&index).cloned(),
            name: storey.name.clone(),
            kind: RvtNodeKind::Storey,
            parent_index: Some(building_index.or(site_index).unwrap_or(project_index)),
            definition_index: None,
            transform: Transform::IDENTITY,
            ifc_type: Some("IfcBuildingStorey".into()),
            predefined_type: None,
            properties: {
                let mut properties = vec![RvtPropertyRecord {
                    set_name: Some("rvt-rs".into()),
                    name: "elevation_feet".into(),
                    value: RvtPropertyValue::Float(storey.elevation_feet),
                }];
                if let Some(source_properties) = model.storey_properties.get(&index) {
                    if let Ok(payload) = serde_json::to_string(source_properties) {
                        properties.push(RvtPropertyRecord {
                            set_name: Some("rvt-rs.storey".into()),
                            name: "source_storey_properties".into(),
                            value: RvtPropertyValue::String(payload),
                        });
                    }
                }
                properties
            },
        });
    }

    // Type records are retained as standalone nodes. The first bridge pass
    // does not guess instance links from names or GUIDs.
    for entity in &model.entities {
        match entity {
            IfcEntity::BuildingElementType { ifc_type, name, description } => {
                nodes.push(RvtNodeRecord {
                    element_id: None,
                    global_id: None,
                    name: name.clone(),
                    kind: RvtNodeKind::Group,
                    parent_index: Some(project_index),
                    definition_index: None,
                    transform: Transform::IDENTITY,
                    ifc_type: Some(ifc_type.clone()),
                    predefined_type: None,
                    properties: description.iter().map(|value| RvtPropertyRecord {
                        set_name: Some("IFC".into()),
                        name: "description".into(),
                        value: RvtPropertyValue::String(value.clone()),
                    }).collect(),
                });
            }
            IfcEntity::TypeObject { name, shape_representations } => {
                nodes.push(RvtNodeRecord {
                    element_id: None,
                    global_id: None,
                    name: name.clone(),
                    kind: RvtNodeKind::Group,
                    parent_index: Some(project_index),
                    definition_index: None,
                    transform: Transform::IDENTITY,
                    ifc_type: Some("IfcTypeObject".into()),
                    predefined_type: None,
                    properties: vec![RvtPropertyRecord {
                        set_name: Some("IFC".into()),
                        name: "shape_representations".into(),
                        value: RvtPropertyValue::Strings(shape_representations.clone()),
                    }],
                });
            }
            _ => {}
        }
    }

    // Representation maps are shared geometry definitions. Their mapping
    // origin is retained in the serialized native payload and applied as an
    // inverse-origin offset on each placement (translation-only origin).
    let mut representation_geometry = Vec::with_capacity(model.representation_maps.len());
    for (index, map) in model.representation_maps.iter().enumerate() {
        let geometry_index = geometries.len();
        representation_geometry.push(geometry_index);
        geometries.push(convert_shape(
            format!("representation_map:{index}"),
            map.name.clone(),
            &map.shape,
            Some(map.origin_feet),
        ));
    }

    // Build explicit reusable type nodes from the ElementId → type ElementId
    // table. `type_guid` on BuildingElement is the Revit ElementId string
    // (the IFC Tag), despite its historical field name.
    let mut type_nodes_by_id = BTreeMap::<u32, usize>::new();
    for type_id in model.element_type_ids.values().copied() {
        if type_nodes_by_id.contains_key(&type_id) { continue; }
        let node_index = nodes.len();
        type_nodes_by_id.insert(type_id, node_index);
        let mut type_properties = Vec::new();
        if let Some(sets) = model.type_property_sets.get(&type_id) {
            for set in sets {
                type_properties.extend(convert_property_set(set));
            }
        }
        nodes.push(RvtNodeRecord {
            element_id: Some(type_id as u64),
            global_id: model.global_ids.types.get(&type_id).cloned(),
            name: format!("Revit Type {type_id}"),
            kind: RvtNodeKind::ElementType,
            parent_index: Some(project_index),
            definition_index: None,
            transform: Transform::IDENTITY,
            ifc_type: Some("RevitElementType".into()),
            predefined_type: None,
            properties: type_properties,
        });
    }

    // One IR source node per IFC entity index for the building elements.
    // Non-element relationships are retained as native diagnostics below;
    // they are not silently interpreted as transform-parent relationships.
    let mut entity_node_indices = vec![None; model.entities.len()];
    for (entity_index, entity) in model.entities.iter().enumerate() {
        if let IfcEntity::BuildingElement {
            ifc_type,
            name,
            type_guid,
            predefined_type,
            storey_index,
            material_index,
            material_layer_set_index,
            material_profile_set_index,
            property_set,
            location_feet,
            rotation_radians,
            extrusion,
            host_element_index,
            solid_shape,
            representation_map_index,
            ..
        } = entity {
            let node_index = nodes.len();
            entity_node_indices[entity_index] = Some(node_index);
            let parent_index = storey_index
                .and_then(|value| storey_nodes.get(value).copied())
                .or(building_index.or(site_index)).or(Some(project_index));
            let global_id = model.global_ids.elements.get(&entity_index).cloned();
            let element_id = type_guid.as_deref().and_then(|value| value.parse::<u32>().ok());
            let definition_index = element_id
                .and_then(|id| model.element_type_ids.get(&id))
                .and_then(|type_id| type_nodes_by_id.get(type_id).copied());
            let mut properties = property_set
                .as_ref()
                .map(convert_property_set)
                .unwrap_or_default();
            properties.push(RvtPropertyRecord {
                set_name: Some("rvt-rs.source".into()),
                name: "ifc_entity_index".into(),
                value: RvtPropertyValue::Unsigned(entity_index as u64),
            });
            if let Some(tag) = type_guid {
                properties.push(RvtPropertyRecord {
                    set_name: Some("IFC".into()),
                    name: "element_tag".into(),
                    value: RvtPropertyValue::String(tag.clone()),
                });
            }
            if let Some(id) = element_id {
                if let Some(type_global_id) = model.global_ids.element_types.get(&id) {
                    properties.push(RvtPropertyRecord {
                        set_name: Some("rvt-rs.relationships".into()),
                        name: "type_global_id".into(),
                        value: RvtPropertyValue::String(type_global_id.clone()),
                    });
                }
                if let Some(type_materials) = model.element_type_materials.get(&id) {
                    properties.push(RvtPropertyRecord {
                        set_name: Some("rvt-rs.type_materials".into()),
                        name: "material_names".into(),
                        value: RvtPropertyValue::Strings(type_materials.clone()),
                    });
                }
                if let Some(layers) = model.element_layers.get(&id) {
                    if let Ok(payload) = serde_json::to_string(layers) {
                        properties.push(RvtPropertyRecord {
                            set_name: Some("rvt-rs.element_layers".into()),
                            name: "serialized_layers".into(),
                            value: RvtPropertyValue::String(payload),
                        });
                    }
                }
            }
            if let Some(material) = material_index {
                properties.push(RvtPropertyRecord {
                    set_name: Some("rvt-rs.relationships".into()),
                    name: "material_index".into(),
                    value: RvtPropertyValue::Unsigned(*material as u64),
                });
            }
            if let Some(index) = material_layer_set_index {
                properties.push(RvtPropertyRecord {
                    set_name: Some("rvt-rs.relationships".into()),
                    name: "material_layer_set_index".into(),
                    value: RvtPropertyValue::Unsigned(*index as u64),
                });
            }
            if let Some(index) = material_profile_set_index {
                properties.push(RvtPropertyRecord {
                    set_name: Some("rvt-rs.relationships".into()),
                    name: "material_profile_set_index".into(),
                    value: RvtPropertyValue::Unsigned(*index as u64),
                });
            }
            if let Some(index) = material_layer_set_index {
                if let Some(layer_set) = model.material_layer_sets.get(*index) {
                    if let Ok(payload) = serde_json::to_string(layer_set) {
                        properties.push(RvtPropertyRecord {
                            set_name: Some("rvt-rs.material".into()),
                            name: "material_layer_set".into(),
                            value: RvtPropertyValue::String(payload),
                        });
                    }
                }
            }
            if let Some(index) = material_profile_set_index {
                if let Some(profile_set) = model.material_profile_sets.get(*index) {
                    if let Ok(payload) = serde_json::to_string(profile_set) {
                        properties.push(RvtPropertyRecord {
                            set_name: Some("rvt-rs.material".into()),
                            name: "material_profile_set".into(),
                            value: RvtPropertyValue::String(payload),
                        });
                    }
                }
            }
            if let Some(cut) = model.opening_cuts.get(&entity_index) {
                if let Ok(payload) = serde_json::to_string(cut) {
                    properties.push(RvtPropertyRecord {
                        set_name: Some("rvt-rs.opening".into()),
                        name: "opening_cut".into(),
                        value: RvtPropertyValue::String(payload),
                    });
                }
            }
            if let Some(pieces) = model.body_pieces.get(&entity_index) {
                properties.push(RvtPropertyRecord {
                    set_name: Some("rvt-rs.geometry".into()),
                    name: "body_piece_entity_indices".into(),
                    value: RvtPropertyValue::Strings(
                        pieces.iter().map(|value| value.to_string()).collect(),
                    ),
                });
            }
            if let Some(size) = model.filler_sizes.get(&entity_index) {
                if let Ok(payload) = serde_json::to_string(size) {
                    properties.push(RvtPropertyRecord {
                        set_name: Some("rvt-rs.opening".into()),
                        name: "filler_size".into(),
                        value: RvtPropertyValue::String(payload),
                    });
                }
            }
            if let Some(usage) = model.material_layer_usages.get(&entity_index) {
                if let Ok(payload) = serde_json::to_string(usage) {
                    properties.push(RvtPropertyRecord {
                        set_name: Some("rvt-rs.material_layer_usage".into()),
                        name: "serialized_usage".into(),
                        value: RvtPropertyValue::String(payload),
                    });
                }
            }
            if let Some(host) = host_element_index {
                properties.push(RvtPropertyRecord {
                    set_name: Some("rvt-rs.relationships".into()),
                    name: "host_entity_index".into(),
                    value: RvtPropertyValue::Unsigned(*host as u64),
                });
            }
            nodes.push(RvtNodeRecord {
                element_id: element_id.map(u64::from),
                global_id,
                name: name.clone(),
                kind: RvtNodeKind::Element,
                parent_index,
                definition_index,
                transform: Transform::IDENTITY,
                ifc_type: Some(ifc_type.clone()),
                predefined_type: predefined_type.clone(),
                properties,
            });

            let geometry_index = if let Some(map_index) = representation_map_index {
                representation_geometry.get(*map_index).copied()
            } else if let Some(shape) = solid_shape {
                let index = geometries.len();
                geometries.push(convert_shape(
                    format!("entity:{entity_index}:solid_shape"),
                    Some(name.clone()),
                    shape,
                    None,
                ));
                Some(index)
            } else if let Some(shape) = extrusion {
                let index = geometries.len();
                geometries.push(RvtGeometryRecord {
                    source_geometry_id: format!("entity:{entity_index}:extrusion"),
                    name: Some(name.clone()),
                    positions_feet: Vec::new(),
                    triangle_indices: Vec::new(),
                    normals: Vec::new(),
                    source_face_ids: Vec::new(),
                    representation_kind: "EXTRUSION".into(),
                    native_shape_payload: serde_json::to_string(shape).ok(),
                });
                Some(index)
            } else {
                None
            };
            if geometry_index.is_none() && representation_map_index.is_some() {
                parser_diagnostics.push(format!(
                    "BuildingElement entity {entity_index} references missing RepresentationMap index {:?}",
                    representation_map_index
                ));
            }

            if let Some(geometry_index) = geometry_index {
                let transform = element_transform(*location_feet, *rotation_radians);
                let transform = if let Some(map_index) = representation_map_index {
                    if let Some(map) = model.representation_maps.get(*map_index) {
                        transform.compose(&translation(
                            [-map.origin_feet[0], -map.origin_feet[1], -map.origin_feet[2]],
                        ))
                    } else {
                        transform
                    }
                } else {
                    transform
                };
                placements.push(RvtPlacementRecord {
                    node_index,
                    geometry_index,
                    transform,
                    material_index: *material_index,
                });
            }
        }
    }

    // Preserve source relationships in the common semantic relationship
    // carrier. These links never alter spatial parent/child transforms.
    let mut relationships = Vec::new();
    for (index, entity) in model.entities.iter().enumerate() {
        let mut add = |kind: RelationshipKind, source_kind: &str, directionality: RelationshipDirectionality,
                       endpoints: Vec<RvtRelationshipEndpoint>| {
            if endpoints.len() < 2 {
                parser_diagnostics.push(format!(
                    "IFC relationship {source_kind} at entity {index} has fewer than two recovered endpoints; source record remains in metadata only"
                ));
                return;
            }
            relationships.push(RvtRelationshipRecord {
                source_entity_index: index,
                kind,
                source_kind: source_kind.into(),
                directionality,
                endpoints,
            });
        };
        match entity {
            IfcEntity::Aggregate { whole, parts } => {
                let mut endpoints = vec![relationship_endpoint("whole", *whole, None, &entity_node_indices)];
                endpoints.extend(parts.iter().map(|part| relationship_endpoint("part", *part, None, &entity_node_indices)));
                add(RelationshipKind::Decomposition, "Aggregate", RelationshipDirectionality::Directed, endpoints);
            }
            IfcEntity::PortConnection { a, a_id, a_index, b, b_id, b_index } => {
                add(RelationshipKind::Connection, "PortConnection", RelationshipDirectionality::Undirected, vec![
                    relationship_endpoint("connector_a", *a, Some(format!("element_id={a_id};connector_index={a_index}")), &entity_node_indices),
                    relationship_endpoint("connector_b", *b, Some(format!("element_id={b_id};connector_index={b_index}")), &entity_node_indices),
                ]);
            }
            IfcEntity::Port { element, id, index: port_index, .. } => {
                add(RelationshipKind::Ownership, "Port", RelationshipDirectionality::Directed, vec![
                    relationship_endpoint("owner", *element, None, &entity_node_indices),
                    source_endpoint("port", index, Some(format!("element_id={id};connector_index={port_index}"))),
                ]);
            }
            IfcEntity::System { id, members, .. } => {
                let mut endpoints = vec![source_endpoint("system", index, Some(format!("system_id={id}")))];
                endpoints.extend(members.iter().map(|member| relationship_endpoint("member", *member, None, &entity_node_indices)));
                add(RelationshipKind::Membership, "System", RelationshipDirectionality::Directed, endpoints);
            }
            IfcEntity::WallCutOpening { host, reference_from, cutter_global_id, .. } => {
                add(RelationshipKind::Voids, "WallCutOpening", RelationshipDirectionality::Directed, vec![
                    relationship_endpoint("host", *host, None, &entity_node_indices),
                    relationship_endpoint(
                        "cutter",
                        *reference_from,
                        cutter_global_id.clone().map(|value| format!("global_id={value}")),
                        &entity_node_indices,
                    ),
                    source_endpoint("opening", index, None),
                ]);
            }
            IfcEntity::VoidOpening { host, .. }
            | IfcEntity::WallProfileOpening { host, .. }
            | IfcEntity::HostedCutOpening { host, .. }
            | IfcEntity::WallProfilePocket { host, .. } => {
                let source_kind = match entity {
                    IfcEntity::VoidOpening { .. } => "VoidOpening",
                    IfcEntity::WallProfileOpening { .. } => "WallProfileOpening",
                    IfcEntity::HostedCutOpening { .. } => "HostedCutOpening",
                    _ => "WallProfilePocket",
                };
                add(RelationshipKind::Voids, source_kind, RelationshipDirectionality::Directed, vec![
                    relationship_endpoint("host", *host, None, &entity_node_indices),
                    source_endpoint("opening", index, None),
                ]);
            }
            IfcEntity::SpaceContainment { space, elements } => {
                let mut endpoints = vec![source_endpoint("space", *space, None)];
                endpoints.extend(elements.iter().map(|element| relationship_endpoint("contained_element", *element, None, &entity_node_indices)));
                add(RelationshipKind::Containment, "SpaceContainment", RelationshipDirectionality::Directed, endpoints);
            }
            IfcEntity::CutterOpeningSet { element, .. } => {
                add(RelationshipKind::Ownership, "CutterOpeningSet", RelationshipDirectionality::Directed, vec![
                    relationship_endpoint("cutter", *element, None, &entity_node_indices),
                    source_endpoint("opening_properties", index, None),
                ]);
            }
            IfcEntity::ElementPropertySet { element, set } => {
                if let Some(node_index) = entity_node_indices.get(*element).and_then(|v| *v) {
                    nodes[node_index].properties.extend(convert_property_set(set));
                }
            }
            _ => {}
        }
    }

    // Promote the recovered compound material sets to parser-neutral records.
    // Their set identity and ordered members are retained independently of
    // element display-material overrides.
    let mut material_compositions = Vec::new();
    for (set_index, set) in model.material_layer_sets.iter().enumerate() {
        let owners = model.entities.iter().enumerate().filter_map(|(entity_index, entity)| {
            match entity {
                IfcEntity::BuildingElement { material_layer_set_index: Some(index), .. }
                    if *index == set_index =>
                {
                    entity_node_indices.get(entity_index).and_then(|value| *value).map(|node_index| {
                        RvtMaterialCompositionOwner {
                            node_index,
                            qualifier: model.material_layer_usages.get(&entity_index)
                                .and_then(|usage| serde_json::to_string(usage).ok()),
                        }
                    })
                }
                _ => None,
            }
        }).collect();
        let entries = set.layers.iter().enumerate().filter_map(|(ordinal, layer)| {
            layer.material_index.map(|material_index| RvtMaterialCompositionEntry {
                material_index,
                ordinal,
                name: layer.name.clone(),
                qualifier: Some(format!("thickness_feet={}", layer.thickness_feet)),
            })
        }).collect();
        material_compositions.push(RvtMaterialCompositionRecord {
            source_key: set_index.to_string(),
            kind: RvtMaterialCompositionKind::LayerSet,
            name: Some(set.name.clone()),
            description: set.description.clone(),
            owners,
            entries,
        });
    }
    for (set_index, set) in model.material_profile_sets.iter().enumerate() {
        let owners = model.entities.iter().enumerate().filter_map(|(entity_index, entity)| {
            match entity {
                IfcEntity::BuildingElement { material_profile_set_index: Some(index), .. }
                    if *index == set_index =>
                {
                    entity_node_indices.get(entity_index).and_then(|value| *value).map(|node_index| {
                        RvtMaterialCompositionOwner { node_index, qualifier: None }
                    })
                }
                _ => None,
            }
        }).collect();
        let entries = set.profiles.iter().enumerate().map(|(ordinal, profile)| {
            RvtMaterialCompositionEntry {
                material_index: profile.material_index,
                ordinal,
                name: Some(profile.profile_name.clone()),
                qualifier: serde_json::to_string(profile).ok(),
            }
        }).collect();
        material_compositions.push(RvtMaterialCompositionRecord {
            source_key: set_index.to_string(),
            kind: RvtMaterialCompositionKind::ProfileSet,
            name: Some(set.name.clone()),
            description: set.description.clone(),
            owners,
            entries,
        });
    }
    for (set_index, set) in model.material_constituent_sets.iter().enumerate() {
        let owners = set.elements.iter().filter_map(|entity_index| {
            entity_node_indices.get(*entity_index).and_then(|value| *value).map(|node_index| {
                RvtMaterialCompositionOwner { node_index, qualifier: None }
            })
        }).collect();
        let entries = set.material_indices.iter().enumerate().map(|(ordinal, material_index)| {
            RvtMaterialCompositionEntry {
                material_index: *material_index,
                ordinal,
                name: set.names.get(ordinal).cloned().filter(|name| !name.is_empty()),
                qualifier: None,
            }
        }).collect();
        material_compositions.push(RvtMaterialCompositionRecord {
            source_key: set_index.to_string(),
            kind: RvtMaterialCompositionKind::ConstituentSet,
            name: None,
            description: None,
            owners,
            entries,
        });
    }

    RvtNormalizedDocument {
        file_name,
        source_path,
        source_version,
        project_name,
        length_unit: UnitSystem::Foot,
        nodes,
        geometries,
        placements,
        materials,
        material_compositions,
        relationships,
        parser_diagnostics,
    }
}

fn relationship_endpoint(
    role: &str,
    entity_index: usize,
    qualifier: Option<String>,
    entity_node_indices: &[Option<usize>],
) -> RvtRelationshipEndpoint {
    let target = entity_node_indices.get(entity_index).and_then(|value| *value)
        .map(RvtRelationshipTarget::NodeIndex)
        .unwrap_or(RvtRelationshipTarget::SourceEntityIndex(entity_index));
    RvtRelationshipEndpoint { role: role.into(), target, qualifier }
}

fn source_endpoint(role: &str, entity_index: usize, qualifier: Option<String>) -> RvtRelationshipEndpoint {
    RvtRelationshipEndpoint {
        role: role.into(),
        target: RvtRelationshipTarget::SourceEntityIndex(entity_index),
        qualifier,
    }
}

fn convert_material(material: &rvt::ifc::MaterialInfo) -> RvtMaterialRecord {
    let base_color = material.color_packed.map(|packed| {
        let red = (packed & 0xff) as f32 / 255.0;
        let green = ((packed >> 8) & 0xff) as f32 / 255.0;
        let blue = ((packed >> 16) & 0xff) as f32 / 255.0;
        let alpha = material.transparency
            .map(|value| (1.0 - value.clamp(0.0, 1.0)) as f32)
            .unwrap_or(1.0);
        [red, green, blue, alpha]
    });
    RvtMaterialRecord {
        name: material.name.clone(),
        base_color,
        // rvt-rs does not expose source-exact metallic/roughness in MaterialInfo.
        metallic: 0.0,
        roughness: 0.8,
    }
}

fn convert_property_set(set: &PropertySet) -> Vec<RvtPropertyRecord> {
    set.properties.iter().map(|property| RvtPropertyRecord {
        set_name: Some(set.name.clone()),
        name: property.name.clone(),
        value: convert_property_value(&property.value),
    }).collect()
}

fn convert_property_value(value: &PropertyValue) -> RvtPropertyValue {
    match value {
        PropertyValue::Text(value)
        | PropertyValue::Label(value)
        | PropertyValue::Identifier(value) => RvtPropertyValue::String(value.clone()),
        PropertyValue::Integer(value) => RvtPropertyValue::Integer(*value),
        PropertyValue::Real(value)
        | PropertyValue::LengthFeet(value)
        | PropertyValue::PositiveLengthFeet(value)
        | PropertyValue::AngleRadians(value)
        | PropertyValue::AreaSquareFeet(value)
        | PropertyValue::VolumeCubicFeet(value)
        | PropertyValue::TimeSeconds(value)
        | PropertyValue::MassPounds(value)
        | PropertyValue::ThermalTransmittance(value)
        | PropertyValue::VolumetricFlowRate(value)
        | PropertyValue::Pressure(value)
        | PropertyValue::Power(value)
        | PropertyValue::ElectricVoltage(value)
        | PropertyValue::ElectricCurrent(value)
        | PropertyValue::Ratio(value) => RvtPropertyValue::Float(*value),
        PropertyValue::CountValue(value) => RvtPropertyValue::Integer(*value),
        PropertyValue::Enumerated(values) => RvtPropertyValue::Strings(values.clone()),
        PropertyValue::Boolean(value) => RvtPropertyValue::Boolean(*value),
        PropertyValue::Logical(Some(value)) => RvtPropertyValue::Boolean(*value),
        PropertyValue::Logical(None) => RvtPropertyValue::Null,
        _ => RvtPropertyValue::String(format!("{value:?}")),
    }
}

fn convert_shape(
    source_geometry_id: String,
    name: Option<String>,
    shape: &SolidShape,
    mapping_origin: Option<[f64; 3]>,
) -> RvtGeometryRecord {
    let (positions_feet, triangle_indices, representation_kind) = match shape {
        SolidShape::FacetedBrep { vertices_feet, triangles } => (
            vertices_feet.clone(),
            flatten_triangles(triangles),
            "FACETED_BREP".to_string(),
        ),
        SolidShape::TriangulatedFaceSet { vertices_feet, triangles } => (
            vertices_feet.clone(),
            flatten_triangles(triangles),
            "TRIANGULATED_FACE_SET".to_string(),
        ),
        _ => (
            Vec::new(),
            Vec::new(),
            format!("{shape:?}").split(['{', '(']).next().unwrap_or("NATIVE_SHAPE").to_string(),
        ),
    };
    let native_shape_payload = match mapping_origin {
        Some(origin) => serde_json::to_string(&serde_json::json!({
            "shape": shape,
            "mapping_origin_feet": origin,
        })).ok(),
        None => serde_json::to_string(shape).ok(),
    };
    RvtGeometryRecord {
        source_geometry_id,
        name,
        positions_feet,
        triangle_indices,
        normals: Vec::new(),
        source_face_ids: Vec::new(),
        representation_kind,
        native_shape_payload,
    }
}

fn flatten_triangles(triangles: &[BrepTriangle]) -> Vec<u32> {
    triangles.iter().flat_map(|triangle| [triangle.0, triangle.1, triangle.2]).collect()
}

fn element_transform(location: Option<[f64; 3]>, rotation: Option<f64>) -> Transform {
    let [x, y, z] = location.unwrap_or([0.0, 0.0, 0.0]);
    // Location and orientation are independent optional fields in the
    // recovered entity record. A missing origin means the world origin; it
    // must not erase a rotation that was decoded successfully.
    let angle = rotation.unwrap_or(0.0);
    let (sin, cos) = angle.sin_cos();
    Transform::from_column_major([
        cos, sin, 0.0, 0.0,
        -sin, cos, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        x, y, z, 1.0,
    ])
}

fn translation(offset: [f64; 3]) -> Transform {
    Transform::from_column_major([
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        offset[0], offset[1], offset[2], 1.0,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_transform_uses_column_major_z_yaw_and_project_translation() {
        let transform = element_transform(Some([10.0, 20.0, 30.0]), Some(std::f64::consts::FRAC_PI_2));
        let point = transform.transform_point([1.0, 0.0, 0.0]).unwrap();
        assert!((point[0] - 10.0).abs() < 1.0e-10);
        assert!((point[1] - 21.0).abs() < 1.0e-10);
        assert!((point[2] - 30.0).abs() < 1.0e-10);
    }

    #[test]
    fn element_transform_preserves_rotation_when_location_is_absent() {
        let transform = element_transform(None, Some(std::f64::consts::FRAC_PI_2));
        let point = transform.transform_point([1.0, 0.0, 0.0]).unwrap();
        assert!(point[0].abs() < 1.0e-10);
        assert!((point[1] - 1.0).abs() < 1.0e-10);
        assert!(point[2].abs() < 1.0e-10);
        assert_eq!(transform.transform_point([0.0, 0.0, 0.0]).unwrap(), [0.0; 3]);
    }

    #[test]
    fn triangles_flatten_without_reordering_vertices() {
        let triangles = [BrepTriangle(2, 0, 1), BrepTriangle(3, 4, 5)];
        assert_eq!(flatten_triangles(&triangles), vec![2, 0, 1, 3, 4, 5]);
    }

    #[test]
    fn material_rgb_decodes_revit_bgr_packed_value() {
        let material = rvt::ifc::MaterialInfo {
            name: "test".into(),
            color_packed: Some(0x00332211),
            transparency: Some(0.25),
        };
        let converted = convert_material(&material);
        let color = converted.base_color.unwrap();
        assert!((color[0] - 0x11 as f32 / 255.0).abs() < 1.0e-6);
        assert!((color[1] - 0x22 as f32 / 255.0).abs() < 1.0e-6);
        assert!((color[2] - 0x33 as f32 / 255.0).abs() < 1.0e-6);
        assert!((color[3] - 0.75).abs() < 1.0e-6);
    }

    /// Set RVT_IR_FIXTURE_PATH to a licensed local RVT fixture and run this
    /// ignored test when fixture-based validation is authorized.
    #[test]
    #[ignore = "requires RVT_IR_FIXTURE_PATH pointing to a real RVT fixture"]
    fn imports_real_rvt_fixture_through_export_pipeline() {
        use std::path::PathBuf;

        let path = PathBuf::from(
            std::env::var_os("RVT_IR_FIXTURE_PATH")
                .expect("set RVT_IR_FIXTURE_PATH to a local RVT fixture"),
        );
        let mut file = rvt::RevitFile::open(&path).expect("open RVT fixture");
        let run = rvt::ifc::run_export(&mut file, &ExportOptions::default())
            .expect("run rvt-rs IFC recovery pipeline");
        let normalized = convert_export_run(
            &run,
            path.file_name().and_then(|name| name.to_str()).unwrap_or("fixture.rvt"),
            Some(path.display().to_string()),
            None,
        );
        let report = RvtAdapter::import(normalized).expect("import normalized RVT into MYcad IR");
        assert!(!report.document.nodes.is_empty());
        assert_eq!(report.document.units, UnitSystem::Foot);
    }
    #[test]
    fn preserves_project_site_building_storey_hierarchy() {
        let mut model = IfcModel::default();
        model.project_name = Some("Campus".into());
        model.global_ids.project = Some("project-guid".into());
        model.global_ids.site = Some("site-guid".into());
        model.global_ids.building = Some("building-guid".into());
        model.building_storeys.push(rvt::ifc::Storey {
            name: "Level 01".into(),
            elevation_feet: 12.0,
        });

        let document = convert_ifc_model(&model, "campus.rvt", None, None);
        assert_eq!(document.nodes.len(), 4);
        assert_eq!(document.nodes[1].kind, RvtNodeKind::Site);
        assert_eq!(document.nodes[1].parent_index, Some(0));
        assert_eq!(document.nodes[2].kind, RvtNodeKind::Building);
        assert_eq!(document.nodes[2].parent_index, Some(1));
        assert_eq!(document.nodes[3].kind, RvtNodeKind::Storey);
        assert_eq!(document.nodes[3].parent_index, Some(2));
        assert_eq!(document.nodes[3].global_id, None);
        let metadata = document.nodes[0].properties.iter()
            .find(|property| property.name == "source_model_metadata_json")
            .expect("document-level source metadata must be retained");
        assert!(matches!(
            &metadata.value,
            RvtPropertyValue::String(payload)
                if payload.contains("\\"classifications\\"")
                    && payload.contains("\\"site_reference\\"")
                    && payload.contains("\\"port_joins_left_out\\"")
        ));
    }

    #[test]
    fn preserves_connector_and_system_relationship_records() {
        let mut model = IfcModel::default();
        model.entities.push(IfcEntity::PortConnection {
            a: 0, a_id: 100, a_index: 0,
            b: 1, b_id: 200, b_index: 1,
        });
        model.entities.push(IfcEntity::Port {
            element: 0,
            id: 100,
            index: 0,
            predefined_type: Some("PIPE".into()),
            flow_direction: Some("SOURCE".into()),
            location_feet: Some([1.0, 2.0, 3.0]),
            direction: Some([1.0, 0.0, 0.0]),
            system_type: Some("PIPING".into()),
        });
        model.entities.push(IfcEntity::System {
            id: 7,
            name: Some("Supply".into()),
            members: vec![0, 1],
        });

        let document = convert_ifc_model(&model, "mep.rvt", None, None);
        let metadata = document.nodes[0].properties.iter()
            .find(|property| property.name == "source_model_metadata_json")
            .expect("document-level source metadata must be retained");
        assert!(matches!(
            &metadata.value,
            RvtPropertyValue::String(payload)
                if payload.contains("\\"PortConnection\\"")
                    && payload.contains("\\"Port\\"")
                    && payload.contains("\\"System\\"")
                    && payload.contains("\\"PIPING\\"")
        ));
        assert_eq!(document.relationships.len(), 3);
        assert_eq!(document.relationships[0].source_kind, "PortConnection");
        assert_eq!(document.relationships[0].kind, RelationshipKind::Connection);
        assert_eq!(document.relationships[0].directionality, RelationshipDirectionality::Undirected);
        assert_eq!(document.relationships[1].source_kind, "Port");
        assert_eq!(document.relationships[2].source_kind, "System");
        assert_eq!(document.relationships[2].kind, RelationshipKind::Membership);
    }
}

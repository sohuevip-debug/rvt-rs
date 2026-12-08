# rvt-rs → MYcad IR bridge contract

## Package boundary

This bridge is an integration package, not a dependency of the `rvt` library. Keep it under `bridges/mycad-ir/` with its own Cargo workspace boundary. It may depend on the local `rvt` package and the `mycad-ir` crate; the root `rvt` package must not depend on MYcad IR.

The bridge input is the public `rvt::ifc::IfcModel` produced by `rvt::ifc::run_export` (or the equivalent exporter entry point), together with its `ExportDiagnostics`. The public `rvt::ifc::scene_graph` is a viewer-oriented hierarchy derived from the IFC model, not a native Revit scene graph. Do not describe this bridge as a direct native Revit object-model adapter.

## Supported source data

- `IfcModel.entities`: `Project`, `BuildingElement`, `BuildingElementType`, `TypeObject`, property-set records, aggregate and relationship records. `BuildingElement.type_guid` is historically named but carries the Revit ElementId string (the IFC Tag) in the public exporter example; parse it as an ID only when numeric.
- `building_storeys` and `global_ids`: storey names/elevations and Revit GlobalIds, indexed by entity/storey/type.
- `element_type_ids`: Revit element-to-type identity mapping.
- `materials`: display names, packed RGB and transparency.
- `representation_maps`: shared reusable family/type shapes.
- `BuildingElement.location_feet` and `rotation_radians`: element placement in model coordinates.
- `BuildingElement.solid_shape` / `extrusion`: recovered shape description; can represent faceted B-Rep, triangulated face set, extrusion, revolution, boolean, sweep, or another IFC shape.
- `ExportDiagnostics`: approximations, omissions, warnings and coverage. A successful IFC export is not evidence that every Revit element or shape was recovered exactly.

## Coordinate and hierarchy rules

- The public IFC model documents geometry and placements in Revit internal feet, with +Z up. Set the IR length unit to `Foot`; do not infer units from project display-unit preferences.
- `location_feet` is an element origin in the project coordinate system. `rotation_radians` is a yaw about +Z and only applies with a location. Construct the IR transform as a column-major matrix.
- Do not nest an element below a host while also retaining its absolute project-space transform. Preserve host/aggregate relationships as explicit native attributes or relationship records until a mathematically correct relative transform is available.
- Storey elevation must not be added to an element transform if the element location is already project-space.
- A scene graph is useful for display ordering, but the bridge should use the model's indexed relationships as source facts and avoid inheriting viewer nesting as transform semantics.

## Geometry mapping policy

1. Map `SolidShape::FacetedBrep` and `SolidShape::TriangulatedFaceSet` to triangle mesh geometry, retaining source representation kind and all available source identity.
2. Keep a representation map as one shared geometry definition and create separate placement records for its occurrences. Preserve the map index and mapping origin as source attributes until their transform composition is implemented and verified.
3. Preserve analytic/CSG/swept shapes (including extrusions, revolutions, boolean results and swept paths) as serialized source-native payloads unless the bridge implements a mathematically correct mesh conversion. Do not label a tessellated approximation as exact B-Rep.
4. A shape with no supported mesh still gets a placement record, source geometry identity, placement and native payload.
5. Preserve per-element material association and per-part material runs. Convert packed RGB `0x00BBGGRR` to normalized RGBA; alpha is derived from source transparency only when present. Metallic/roughness are not supplied as source-exact Revit values by this model and must be marked as defaults/derived rather than source data.
6. Preserve property value kinds and property-set names. Unsupported dimensional property variants should remain typed native attributes rather than being flattened into formatted display strings.

## Explicit limitations

This bridge starts from the IFC-oriented recovered model, not the original Revit database graph. It cannot restore data that the exporter did not expose. The initial implementation must not claim full Revit geometry coverage, parametric editability, exact analytic B-Rep for serialized shapes, or complete source topology identity. The `ExportDiagnostics` and each retained native payload are part of the import result's fidelity record.

## Implementation status

The first conversion pass is now present in `src/lib.rs`:

- [x] Isolated bridge package with its own Cargo workspace boundary; the root `rvt` crate does not depend on MYcad IR.
- [x] `convert_ifc_model`, `convert_export_result` and `convert_export_run` entry points; the production `ExportRun` path also retains exporter notes and unread-stream records.
- [x] Project/site/building/storey/element nodes where spatial GlobalIds are available, IFC type records retained as groups, and reusable Revit type nodes built from `element_type_ids`; storey elevations remain properties, and IFC entity-index provenance is retained.
- [x] Element placement as a column-major Z-yaw + project-space translation; storey nodes remain identity to avoid double-applying elevation.
- [x] Triangle extraction for `FacetedBrep` and `TriangulatedFaceSet`.
- [x] Shared `RepresentationMap` geometry with a separate placement per referencing element; mapping-origin translation is inverted in the placement.
- [x] Non-mesh solid/extrusion payload preservation, material RGB/transparency mapping, and exporter diagnostics serialization.
- [x] Host references and aggregate relationships retained as source properties/diagnostics rather than guessed hierarchy transforms; storey properties, material layer/profile set definitions, opening-cut/filler metadata, and body-piece entity references are retained as serialized properties.
- [x] Basic helper tests for transforms, triangle order and material channel decoding, plus project/site/building/storey hierarchy coverage (added, not run).
- [x] Opt-in real-file integration test using `RVT_IR_FIXTURE_PATH` and the actual `run_export` pipeline (added as ignored; not run).

## Known gaps in this first pass

- `BuildingElement.type_guid` is parsed as a Revit ElementId only when its string is numeric; the original tag string and IFC entity index are also retained. If it is not numeric, the bridge does not fabricate an ElementId.
- Revit type nodes are linked through `element_type_ids` where a numeric ElementId is available, and `type_property_sets` are attached. The actual human-readable Revit type name is still unavailable on this join; IFC `BuildingElementType` / `TypeObject` records are retained separately as groups.
- Scalar dimensional/physical values, counts and enumerations map to float/integer/string-array properties. Heterogeneous nested lists still fall back to their debug representation and need a richer IR property-value model.
- Layer/profile material set definitions, layer runs and layer-usage records are retained as serialized properties, not yet mapped to dedicated IR material-layer/profile records. Opening-cut/filler metadata is retained, but opening geometry and semantic opening nodes are not yet normalized. Connector/port/system relationships, spaces, and classification records remain unmapped.
- Faceted BRep is currently imported as a triangle mesh, not as exact IR B-Rep topology. The exporter does not supply per-triangle source face IDs through this path.
- Extrusions, revolutions, booleans, sweeps and other non-triangle shapes are retained as JSON native payloads; they are not evaluated, tessellated or editable in IR.
- Mapping-origin handling currently applies translation only; non-identity orientation/scale is not represented by the present `RepresentationMap` model.
- Real RVT fixture coverage is still pending; an ignored integration test now provides the execution path once a licensed local fixture is supplied.

The bridge is an initial, honest recovery adapter—not a claim of complete Revit fidelity. Compile and tests have not been run. Run them only when explicitly authorized.

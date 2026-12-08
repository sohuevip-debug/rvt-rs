# rvt-rs → MYcad IR bridge contract

## Package boundary

This bridge is an integration package, not a dependency of the `rvt` library. Keep it under `bridges/mycad-ir/` with its own Cargo workspace boundary. It may depend on the local `rvt` package and the `mycad-ir` crate; the root `rvt` package must not depend on MYcad IR.

The bridge input is the public `rvt::ifc::IfcModel` produced by `rvt::ifc::run_export` (or the equivalent exporter entry point), together with its `ExportDiagnostics`. The public `rvt::ifc::scene_graph` is a viewer-oriented hierarchy derived from the IFC model, not a native Revit scene graph. Do not describe this bridge as a direct native Revit object-model adapter.

## Supported source data

- `IfcModel.entities`: `Project`, `BuildingElement`, `BuildingElementType`, `TypeObject`, property-set records, aggregate and relationship records.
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

## Implementation sequence

- [ ] Add the isolated bridge package and public `IfcModel → RvtNormalizedDocument` conversion entry point.
- [ ] Map identity, storeys, element types, typed properties and diagnostics.
- [ ] Map triangle-bearing shapes and shared representation maps without duplicating geometry.
- [ ] Preserve non-mesh shape payloads and host/aggregate relationships.
- [ ] Add synthetic model tests and a real geometry-bearing RVT fixture test.
- [ ] Only after review, run compile/tests when explicitly authorized.

"""Imports each model file named in UNREALRS_IMPORT (separated by ';') with
Unreal's default importer and writes, per file, the imported static meshes:
their triangles' corners in Unreal units and the material each one uses.
Output: UNREALRS_IMPORT_OUT, JSON lines."""
import json, os, unreal

files = [f for f in os.environ["UNREALRS_IMPORT"].split(";") if f]
out = open(os.environ["UNREALRS_IMPORT_OUT"], "w")
tools = unreal.AssetToolsHelpers.get_asset_tools()
for n, path in enumerate(files):
    dest = "/Game/Imported/F%d" % n
    task = unreal.AssetImportTask()
    task.filename = path
    task.destination_path = dest
    task.automated = True
    task.save = False
    task.replace_existing = True
    tools.import_asset_tasks([task])
    assets = unreal.EditorAssetLibrary.list_assets(dest, recursive=True)
    for a in sorted(assets):
        obj = unreal.load_asset(a)
        rec = {"file": os.path.basename(path), "asset": a, "class": obj.get_class().get_name()}
        if isinstance(obj, unreal.StaticMesh):
            rec["materials"] = [str(m.material_slot_name) for m in obj.static_materials]
            sections = []
            for s in range(obj.get_num_sections(0)):
                v, t, *_ = unreal.ProceduralMeshLibrary.get_section_from_static_mesh(obj, 0, s)
                tris = [[[round(c, 4) for c in (v[t[i+k]].x, v[t[i+k]].y, v[t[i+k]].z)] for k in range(3)]
                        for i in range(0, len(t), 3)]
                sections.append(tris)
            rec["sections"] = sections
            b = obj.get_bounding_box()
            rec["bounds"] = [[b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]]
        elif isinstance(obj, unreal.MaterialInstance):
            rec["vectors"] = {str(p.parameter_info.name): [p.parameter_value.r, p.parameter_value.g, p.parameter_value.b, p.parameter_value.a]
                              for p in obj.vector_parameter_values}
            rec["parent"] = obj.parent.get_path_name() if obj.parent else None
        out.write(json.dumps(rec) + "\n")
out.close()

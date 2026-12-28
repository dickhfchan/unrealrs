"""Imports each model file named in UNREALRS_IMPORT (separated by ';') with
Unreal's default importer and writes, per file, the imported static meshes:
their triangles' corners in Unreal units, the normal and UV of each corner,
and the material each one uses; materials' colour and texture parameters;
textures' sizes.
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
            sections, normals, uvs = [], [], []
            for s in range(obj.get_num_sections(0)):
                v, t, n, uv, _ = unreal.ProceduralMeshLibrary.get_section_from_static_mesh(obj, 0, s)
                corners = [range(i, i + 3) for i in range(0, len(t), 3)]
                sections.append([[[round(c, 4) for c in (v[t[k]].x, v[t[k]].y, v[t[k]].z)] for k in tri] for tri in corners])
                normals.append([[[round(c, 4) for c in (n[t[k]].x, n[t[k]].y, n[t[k]].z)] for k in tri] for tri in corners] if len(n) else [])
                uvs.append([[[round(c, 4) for c in (uv[t[k]].x, uv[t[k]].y)] for k in tri] for tri in corners] if len(uv) else [])
            rec["sections"] = sections
            rec["normals"] = normals
            rec["uvs"] = uvs
            b = obj.get_bounding_box()
            rec["bounds"] = [[b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]]
        elif isinstance(obj, unreal.MaterialInstance):
            rec["vectors"] = {str(p.parameter_info.name): [p.parameter_value.r, p.parameter_value.g, p.parameter_value.b, p.parameter_value.a]
                              for p in obj.vector_parameter_values}
            rec["textures"] = {str(p.parameter_info.name): p.parameter_value.get_path_name() if p.parameter_value else None
                               for p in obj.texture_parameter_values}
            rec["scalars"] = {str(p.parameter_info.name): p.parameter_value for p in obj.scalar_parameter_values}
            rec["parent"] = obj.parent.get_path_name() if obj.parent else None
        elif isinstance(obj, unreal.Texture2D):
            rec["size"] = [obj.blueprint_get_size_x(), obj.blueprint_get_size_y()]
            rec["srgb"] = obj.get_editor_property("srgb")
        out.write(json.dumps(rec) + "\n")
out.close()

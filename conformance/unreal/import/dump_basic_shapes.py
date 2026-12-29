"""Writes the engine's basic shapes (/Engine/BasicShapes/*) as Unreal has
them: bounds, triangle count, each corner, and the simple collision the
asset carries. Output: UNREALRS_IMPORT_OUT, JSON lines."""
import json, os, re, unreal


def vec(text):
    m = re.findall(r"[xyzXYZ][:=]\s*(-?[0-9.e+-]+)", text)
    return [round(float(c), 4) for c in m[:3]]


def hull(e):
    text = e.export_text()
    data = text[text.index("VertexData=") : text.index("IndexData=") if "IndexData=" in text else len(text)]
    return [[round(float(c), 3) for c in p] for p in re.findall(r"X=(-?[0-9.e+-]+),Y=(-?[0-9.e+-]+),Z=(-?[0-9.e+-]+)", data)]


out = open(os.environ["UNREALRS_IMPORT_OUT"], "w")
for name in ["Cube", "Sphere", "Cylinder", "Cone", "Plane"]:
    obj = unreal.load_asset("/Engine/BasicShapes/" + name)
    rec = {"shape": name, "class": obj.get_class().get_name()}
    b = obj.get_bounding_box()
    rec["bounds"] = [[b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]]
    tris = []
    for s in range(obj.get_num_sections(0)):
        v, t, n, uv, _ = unreal.ProceduralMeshLibrary.get_section_from_static_mesh(obj, 0, s)
        for i in range(0, len(t), 3):
            tris.append([[round(c, 4) for c in (v[t[k]].x, v[t[k]].y, v[t[k]].z)] for k in range(i, i + 3)])
    rec["triangles"] = len(tris)
    rec["points"] = len(set(tuple(p) for t in tris for p in t))
    # The highest point and the radius of the points there: which way a cone points.
    top = max(p[2] for t in tris for p in t)
    rec["top"] = [top, max((p[0] ** 2 + p[1] ** 2) ** 0.5 for t in tris for p in t if p[2] > top - 0.01)]
    rec["materials"] = [m.material_interface.get_path_name() if m.material_interface else None for m in obj.static_materials]
    body = obj.get_editor_property("body_setup")
    if body:
        agg = body.get_editor_property("agg_geom")
        rec["collision"] = {
            "boxes": [[e.get_editor_property(k) for k in ("x", "y", "z")] + [vec(str(e.get_editor_property("center")))] for e in agg.get_editor_property("box_elems")],
            "spheres": [[e.get_editor_property("radius"), vec(str(e.get_editor_property("center")))] for e in agg.get_editor_property("sphere_elems")],
            "capsules": [[e.get_editor_property("radius"), e.get_editor_property("length")] for e in agg.get_editor_property("sphyl_elems")],
            "convex": [hull(e) for e in agg.get_editor_property("convex_elems")],
        }
    out.write(json.dumps(rec) + "\n")
out.close()

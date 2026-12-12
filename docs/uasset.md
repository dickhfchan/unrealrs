# Should unrealrs read `.uasset` / `.umap` files?

> **Status:** the exporter recommended below now exists:
> `conformance/unreal/export/export.sh <map> <out.ues>` writes a level as a scene script, and the
> recorder's `export` command does the same mid-scene. See "Level exporter" in
> `conformance/unreal/README.md`.

**Recommendation: no, not directly. Export from inside Unreal instead.** Add an exporter to the
conformance plugin that walks a loaded level through Unreal's public API and writes it out as an
unrealrs scene. unrealrs keeps reading only its own documented formats.

## What reading them directly would take

- **There is no public specification.** Epic does not document the package format. It is defined by
  the engine's own serialization code and changes between engine versions: summary layout, name and
  import/export tables, custom versions, bulk data, and the I/O store containers (`.utoc`/`.ucas`)
  that cooked UE5 builds use.
- **The community parsers are not clean-room.**
  - [UAssetAPI](https://github.com/atenfyr/UAssetAPI) (C#) and
    [unreal_asset](https://docs.rs/unreal_asset/) (Rust) are reverse-engineered from the engine.
  - [uasset-rs](https://github.com/jorgenpt/uasset-rs) says outright that "most of the format has been
    gleaned from Unreal Engine's own parsing code".
  - Copying any of them, or reading their code to design ours, would carry Epic's source into
    unrealrs second-hand. That breaks the project's clean-room rule (see Constraints in `README.md`).
    Depending on them as crates breaks the no-dependencies rule.
- **Cooked UE5 assets are often unversioned.** Their properties have no tags, so a reader needs a
  mapping file (`.usmap`) dumped from the running game's reflection data
  ([UAssetAPI docs](https://atenfyr.github.io/UAssetAPI/print.html)). That is fragile and, for
  shipped games, outside this project's purpose.
- **Even a perfect reader gives little that is useful here.** What unrealrs can simulate from a level
  is actor classes, transforms, collision shapes and movement settings. Most of a package is meshes,
  materials, textures and Blueprint bytecode, which a headless gameplay runtime cannot use without
  re-implementing far more of the engine.
- **A clean-room route exists, but it is expensive.** The format could be learned black-box, by
  saving small assets in the editor and diffing the bytes, as the movement work learns from
  recordings. That would be months of work, would track every engine version, and would still have
  to work around the bulk-data and cooked-container formats.

## Licensing

- Epic's FAQ says the EULA has
  [no blanket prohibition on using Unreal Engine in connection with other engines](https://gateway.unrealengine.com/en-US/faq).
  Assets a user makes remain theirs and can be used elsewhere, as long as they do not carry engine
  code ([EULA](https://www.unrealengine.com/en-US/eula)).
- Content Epic marks "UE-Only", and Epic-provided sample content, is restricted to Unreal by the
  [Epic Content License Agreement](https://www.unrealengine.com/en-US/eula/content).
- An importer therefore could not be offered for those packages in any case. That rules out the
  obvious test material.

## The alternative: export through the engine

The conformance plugin already runs inside Unreal and drives it through public API (`SpawnActor`,
`SetCollisionProfileName`, `UCharacterMovementComponent` properties by reflection). An exporter would
do the same in reverse:

1. Open a level, then for each actor write its class (mapped to the nearest unrealrs class), name,
   transform, attachment, and the shapes of its collision components.
   - Simple collision (boxes, spheres, capsules) exports directly.
   - Mesh collision can be reported as unsupported, or approximated by bounds.
2. Write movement settings by their Unreal names, the same keys the recorder and unrealrs already
   share.
3. Write the result as a `.ues` script, or as the JSON that `save`/`load` use, which unrealrs reads
   today.

This uses only the public engine API, inside Unreal, where the EULA allows it. It needs no
knowledge of the binary format and survives engine upgrades as well as the API does. It can also be
checked the way everything else here is: export a level, record it in Unreal, run it in unrealrs and
compare.

**Cost:** about the size of the recorder's `spawn` command, run in the other direction. Done:
`LevelExporter.cpp` in the conformance project.

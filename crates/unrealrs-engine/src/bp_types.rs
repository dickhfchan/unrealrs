//! Blueprint's user-defined types: structs (`UUserDefinedStruct`), enums
//! (`UUserDefinedEnum`) and data tables (`UDataTable`, rows of one struct,
//! from the scene or a CSV file). Scripts make a struct by calling it
//! (`Item("Sword", 2)`), read and set its fields (`it.Count`), name an enum's
//! values as `EState.Walking`, and read a table with `GetDataTableRow`.

use std::collections::HashMap;

use unrealrs_core::{Rotator, Vector};

use crate::blueprint::BpValue;

/// A struct field's type.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldType {
    Bool,
    Int,
    Float,
    String,
    Vector,
    Rotator,
    Actor,
    Array,
    Map,
    Struct(String),
    Enum(String),
}

impl FieldType {
    fn parse(text: &str, types: &BpTypes) -> Result<FieldType, String> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "bool" | "boolean" => FieldType::Bool,
            "int" | "integer" | "int64" | "byte" => FieldType::Int,
            "float" | "double" | "real" => FieldType::Float,
            "string" | "str" | "name" | "text" => FieldType::String,
            "vector" => FieldType::Vector,
            "rotator" => FieldType::Rotator,
            "actor" | "object" => FieldType::Actor,
            "array" => FieldType::Array,
            "map" => FieldType::Map,
            _ if types.structs.contains_key(&text.to_ascii_lowercase()) => {
                FieldType::Struct(types.structs[&text.to_ascii_lowercase()].name.clone())
            }
            _ if types.enums.contains_key(&text.to_ascii_lowercase()) => {
                FieldType::Enum(types.enums[&text.to_ascii_lowercase()].name.clone())
            }
            _ => {
                return Err(format!(
                    "unknown type '{text}' (bool, int, float, string, vector, rotator, actor, \
                     array, map, or a struct or enum defined before)"
                ))
            }
        })
    }

    /// The value a field of this type starts with.
    fn default_value(&self, types: &BpTypes) -> BpValue {
        match self {
            FieldType::Bool => BpValue::Bool(false),
            FieldType::Int => BpValue::Int(0),
            FieldType::Float => BpValue::Float(0.0),
            FieldType::String => BpValue::Str(String::new()),
            FieldType::Vector => BpValue::Vector(Vector::ZERO),
            FieldType::Rotator => BpValue::Rotator(Rotator::ZERO),
            FieldType::Actor => BpValue::None,
            FieldType::Array => BpValue::Array(Vec::new()),
            FieldType::Map => BpValue::Map(Vec::new()),
            FieldType::Struct(name) => types.make(name, Vec::new()).unwrap_or(BpValue::None),
            FieldType::Enum(name) => types.enum_value(name, 0).unwrap_or(BpValue::None),
        }
    }

    /// A value of this type written as text: in a scene line or a CSV cell.
    fn parse_value(&self, text: &str, types: &BpTypes) -> Result<BpValue, String> {
        let text = text.trim();
        let bad = |what: &str| format!("'{text}' is not {what}");
        Ok(match self {
            FieldType::Bool => match text.to_ascii_lowercase().as_str() {
                "true" | "1" => BpValue::Bool(true),
                "false" | "0" | "" => BpValue::Bool(false),
                _ => return Err(bad("true or false")),
            },
            FieldType::Int => BpValue::Int(text.parse().map_err(|_| bad("a whole number"))?),
            FieldType::Float => BpValue::Float(
                text.parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .ok_or_else(|| bad("a number"))?,
            ),
            FieldType::String => BpValue::Str(unquote(text).to_string()),
            FieldType::Vector => {
                let [x, y, z] = three(text).ok_or_else(|| bad("x,y,z"))?;
                BpValue::Vector(Vector::new(x, y, z))
            }
            FieldType::Rotator => {
                let [p, y, r] = three(text).ok_or_else(|| bad("pitch,yaw,roll"))?;
                BpValue::Rotator(Rotator::new(p, y, r))
            }
            FieldType::Enum(name) => {
                let def = types
                    .enum_def(name)
                    .ok_or_else(|| format!("no enum '{name}'"))?;
                let i = def
                    .index(unquote(text))
                    .ok_or_else(|| format!("'{text}' is not a value of {name}"))?;
                types.enum_value(name, i).unwrap_or(BpValue::None)
            }
            FieldType::Actor | FieldType::Array | FieldType::Map | FieldType::Struct(_) => {
                if text.is_empty() {
                    self.default_value(types)
                } else {
                    return Err(format!("a {self:?} field cannot be written as text"));
                }
            }
        })
    }
}

fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(text)
}

fn three(text: &str) -> Option<[f64; 3]> {
    let n: Vec<f64> = unquote(text)
        .split(',')
        .map(|s| s.trim().parse::<f64>().ok().filter(|f| f.is_finite()))
        .collect::<Option<_>>()?;
    <[f64; 3]>::try_from(n).ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructDef {
    pub name: String,
    /// Each field's name, type and default, in order.
    pub fields: Vec<(String, FieldType, BpValue)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumDef {
    pub name: String,
    pub values: Vec<String>,
}

impl EnumDef {
    pub fn index(&self, value: &str) -> Option<usize> {
        // `EState::Walking` and `NewEnumerator1`-style names are written bare.
        let value = value.rsplit("::").next().unwrap_or(value);
        self.values
            .iter()
            .position(|v| v.eq_ignore_ascii_case(value))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataTable {
    pub name: String,
    pub row_struct: String,
    /// Each row's name and value, in order.
    pub rows: Vec<(String, BpValue)>,
}

/// A world's user-defined types and tables, by lower-case name.
#[derive(Clone, Debug, Default)]
pub struct BpTypes {
    pub structs: HashMap<String, StructDef>,
    pub enums: HashMap<String, EnumDef>,
    pub tables: HashMap<String, DataTable>,
}

impl BpTypes {
    pub fn struct_def(&self, name: &str) -> Option<&StructDef> {
        self.structs.get(&name.to_ascii_lowercase())
    }

    pub fn enum_def(&self, name: &str) -> Option<&EnumDef> {
        self.enums.get(&name.to_ascii_lowercase())
    }

    pub fn table(&self, name: &str) -> Option<&DataTable> {
        self.tables.get(&name.to_ascii_lowercase())
    }

    /// The enum's `index`th value.
    pub fn enum_value(&self, name: &str, index: usize) -> Option<BpValue> {
        let def = self.enum_def(name)?;
        let value = def.values.get(index)?;
        Some(BpValue::Enum(Box::new((def.name.clone(), value.clone()))))
    }

    /// A struct (`Make<Struct>`): the given values in field order, the rest
    /// their defaults.
    pub fn make(&self, name: &str, values: Vec<BpValue>) -> Result<BpValue, String> {
        let def = self
            .struct_def(name)
            .ok_or_else(|| format!("no struct '{name}'"))?;
        if values.len() > def.fields.len() {
            return Err(format!(
                "{}: takes at most {} values, got {}",
                def.name,
                def.fields.len(),
                values.len()
            ));
        }
        let mut values = values.into_iter();
        let mut fields = Vec::with_capacity(def.fields.len());
        for (field, kind, default) in &def.fields {
            let v = match values.next() {
                Some(v) => check(kind, v, &def.name, field)?,
                None => default.clone(),
            };
            fields.push((field.clone(), v));
        }
        Ok(BpValue::Struct(Box::new(crate::blueprint::BpStruct {
            name: def.name.clone(),
            fields,
        })))
    }

    /// The type of a struct's field, to check a value set on it.
    pub fn field_type(&self, structure: &str, field: &str) -> Option<&FieldType> {
        self.struct_def(structure)?
            .fields
            .iter()
            .find(|(f, _, _)| f.eq_ignore_ascii_case(field))
            .map(|(_, t, _)| t)
    }

    /// Checks `v` may go in `structure`'s `field`, converting an int to a float.
    pub fn check_field(&self, structure: &str, field: &str, v: BpValue) -> Result<BpValue, String> {
        match self.field_type(structure, field) {
            Some(kind) => check(&kind.clone(), v, structure, field),
            None => Err(format!("struct {structure} has no field '{field}'")),
        }
    }
}

/// Whether `v` is of type `kind`, as a struct's `field`.
fn check(kind: &FieldType, v: BpValue, structure: &str, field: &str) -> Result<BpValue, String> {
    let ok = match (kind, &v) {
        (_, BpValue::None) => matches!(kind, FieldType::Actor | FieldType::Struct(_)),
        (FieldType::Bool, BpValue::Bool(_))
        | (FieldType::Int, BpValue::Int(_))
        | (FieldType::Float, BpValue::Float(_))
        | (FieldType::String, BpValue::Str(_))
        | (FieldType::Vector, BpValue::Vector(_))
        | (FieldType::Rotator, BpValue::Rotator(_))
        | (FieldType::Actor, BpValue::Actor(_))
        | (FieldType::Array, BpValue::Array(_))
        | (FieldType::Map, BpValue::Map(_)) => true,
        (FieldType::Float, BpValue::Int(i)) => {
            return Ok(BpValue::Float(*i as f64));
        }
        (FieldType::Struct(s), BpValue::Struct(x)) => x.name.eq_ignore_ascii_case(s),
        (FieldType::Enum(e), BpValue::Enum(x)) => x.0.eq_ignore_ascii_case(e),
        _ => false,
    };
    if ok {
        Ok(v)
    } else {
        Err(format!(
            "{structure}.{field} is {}, cannot hold {}",
            kind_name(kind),
            v.type_name()
        ))
    }
}

fn kind_name(kind: &FieldType) -> String {
    match kind {
        FieldType::Struct(s) | FieldType::Enum(s) => s.clone(),
        other => format!("{other:?}").to_ascii_lowercase(),
    }
}

/// Splits a CSV line into cells: commas outside double quotes, `""` a quote.
fn csv_cells(line: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cells.last_mut().expect("one cell").push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => cells.push(String::new()),
            c => cells.last_mut().expect("one cell").push(c),
        }
    }
    cells
}

/// Reads a data table's rows from CSV text, as Unreal imports one: a header
/// naming the row name column first (`---` or `Name`) and then fields, and a
/// row per line.
pub fn rows_from_csv(
    types: &BpTypes,
    row_struct: &str,
    text: &str,
) -> Result<Vec<(String, BpValue)>, String> {
    let def = types
        .struct_def(row_struct)
        .ok_or_else(|| format!("no struct '{row_struct}'"))?
        .clone();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = csv_cells(lines.next().ok_or("the CSV file is empty")?);
    let columns: Vec<usize> = header[1..]
        .iter()
        .map(|h| {
            def.fields
                .iter()
                .position(|(f, _, _)| f.eq_ignore_ascii_case(h.trim()))
                .ok_or_else(|| format!("CSV column '{}' is not a field of {}", h.trim(), def.name))
        })
        .collect::<Result<_, _>>()?;
    let mut rows = Vec::new();
    for (n, line) in lines.enumerate() {
        let cells = csv_cells(line);
        let row = cells[0].trim().to_string();
        let mut values: Vec<BpValue> = def.fields.iter().map(|(_, _, d)| d.clone()).collect();
        for (cell, &field) in cells[1..].iter().zip(&columns) {
            values[field] = def.fields[field]
                .1
                .parse_value(cell, types)
                .map_err(|e| format!("CSV line {}: {}: {e}", n + 2, def.fields[field].0))?;
        }
        rows.push((row, types.make(&def.name, values)?));
    }
    Ok(rows)
}

/// The scene commands `struct`, `enum`, `datatable` and `row`. `read` reads
/// a file named by `datatable ... file=`.
pub fn command(
    types: &mut BpTypes,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
    read: &dyn Fn(&str) -> Result<String, String>,
) -> Result<(), String> {
    let new_name = |name: &str| -> Result<(), String> {
        let key = name.to_ascii_lowercase();
        if types.structs.contains_key(&key) || types.enums.contains_key(&key) {
            return Err(format!("'{name}' is already a struct or enum"));
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || !name.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            return Err(format!("'{name}' is not a name (letters, digits and _)"));
        }
        Ok(())
    };
    match (command, positional) {
        // struct <Name> <Field>:<type> ... [<Field>=<default> ...]
        ("struct", [name, fields @ ..]) if !fields.is_empty() => {
            new_name(name)?;
            let mut def = StructDef {
                name: name.to_string(),
                fields: Vec::new(),
            };
            for spec in fields {
                let (field, rest) = spec
                    .split_once(':')
                    .ok_or_else(|| format!("struct: expected Field:type, got '{spec}'"))?;
                let kind = rest;
                let default = pairs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(field))
                    .map(|(_, v)| *v);
                if def
                    .fields
                    .iter()
                    .any(|(f, _, _)| f.eq_ignore_ascii_case(field))
                {
                    return Err(format!("struct {name}: field '{field}' is named twice"));
                }
                let kind = FieldType::parse(kind, types)?;
                let value = match default {
                    Some(d) => kind
                        .parse_value(d, types)
                        .map_err(|e| format!("struct {name}: {field}: {e}"))?,
                    None => kind.default_value(types),
                };
                def.fields.push((field.to_string(), kind, value));
            }
            if let Some((k, _)) = pairs
                .iter()
                .find(|(k, _)| !def.fields.iter().any(|(f, _, _)| f.eq_ignore_ascii_case(k)))
            {
                return Err(format!("struct {name}: '{k}=' is not one of its fields"));
            }
            types.structs.insert(name.to_ascii_lowercase(), def);
            Ok(())
        }
        // enum <Name> <Value> ...
        ("enum", [name, values @ ..]) if !values.is_empty() => {
            new_name(name)?;
            if values.len() > 255 {
                return Err("an enum has at most 255 values".into());
            }
            let mut def = EnumDef {
                name: name.to_string(),
                values: Vec::new(),
            };
            for v in values {
                if def.index(v).is_some() {
                    return Err(format!("enum {name}: '{v}' is named twice"));
                }
                def.values.push(v.to_string());
            }
            types.enums.insert(name.to_ascii_lowercase(), def);
            Ok(())
        }
        // datatable <Table> <Struct> [file=rows.csv]
        ("datatable", [table, row_struct]) => {
            let def = types
                .struct_def(row_struct)
                .ok_or_else(|| format!("no struct '{row_struct}' (define it with struct)"))?;
            let mut t = DataTable {
                name: table.to_string(),
                row_struct: def.name.clone(),
                rows: Vec::new(),
            };
            for &(k, v) in pairs {
                match k {
                    "file" => t.rows = rows_from_csv(types, row_struct, &read(v)?)?,
                    _ => return Err(format!("unknown datatable option '{k}'")),
                }
            }
            types.tables.insert(table.to_ascii_lowercase(), t);
            Ok(())
        }
        // row <Table> <Row> [Field=value ...]
        ("row", [table, row]) => {
            let t = types
                .table(table)
                .ok_or_else(|| format!("no data table '{table}'"))?;
            let def = types
                .struct_def(&t.row_struct)
                .ok_or("the table's struct is gone")?
                .clone();
            let mut values: Vec<BpValue> = def.fields.iter().map(|(_, _, d)| d.clone()).collect();
            for &(k, v) in pairs {
                let i = def
                    .fields
                    .iter()
                    .position(|(f, _, _)| f.eq_ignore_ascii_case(k))
                    .ok_or_else(|| format!("{} has no field '{k}'", def.name))?;
                values[i] = def.fields[i]
                    .1
                    .parse_value(v, types)
                    .map_err(|e| format!("row {row}: {k}: {e}"))?;
            }
            let value = types.make(&def.name, values)?;
            let t = types
                .tables
                .get_mut(&table.to_ascii_lowercase())
                .expect("found above");
            t.rows.retain(|(r, _)| !r.eq_ignore_ascii_case(row));
            t.rows.push((row.to_string(), value));
            Ok(())
        }
        _ => Err(format!("bad {command} command")),
    }
}

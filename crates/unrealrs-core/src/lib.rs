//! Core value types that follow Unreal Engine's documented conventions:
//! left-handed, Z-up, X-forward, centimetres, degrees, double precision (UE5 LWC).

use std::ops::{Add, Div, Mul, Neg, Sub};

/// `FVector`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vector {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vector {
    pub const ZERO: Vector = Vector::new(0.0, 0.0, 0.0);
    pub const ONE: Vector = Vector::new(1.0, 1.0, 1.0);
    pub const FORWARD: Vector = Vector::new(1.0, 0.0, 0.0);
    pub const RIGHT: Vector = Vector::new(0.0, 1.0, 0.0);
    pub const UP: Vector = Vector::new(0.0, 0.0, 1.0);

    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    pub fn dot(self, o: Vector) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Vector) -> Vector {
        Vector::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn size_squared(self) -> f64 {
        self.dot(self)
    }
    pub fn size(self) -> f64 {
        self.size_squared().sqrt()
    }
    pub fn dist(a: Vector, b: Vector) -> f64 {
        (a - b).size()
    }
    pub fn equals(self, o: Vector, tolerance: f64) -> bool {
        (self.x - o.x).abs() <= tolerance
            && (self.y - o.y).abs() <= tolerance
            && (self.z - o.z).abs() <= tolerance
    }
    /// Parses `"x,y,z"`.
    pub fn parse(s: &str) -> Option<Vector> {
        let mut it = s.split(',').map(|p| p.trim().parse::<f64>());
        let v = Vector::new(it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
        it.next().is_none().then_some(v)
    }
    pub fn to_json(self) -> String {
        format!("[{},{},{}]", num(self.x), num(self.y), num(self.z))
    }
}

impl Add for Vector {
    type Output = Vector;
    fn add(self, o: Vector) -> Vector {
        Vector::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for Vector {
    type Output = Vector;
    fn sub(self, o: Vector) -> Vector {
        Vector::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f64> for Vector {
    type Output = Vector;
    fn mul(self, s: f64) -> Vector {
        Vector::new(self.x * s, self.y * s, self.z * s)
    }
}
/// Component-wise, as in `FVector::operator*(FVector)`.
impl Mul<Vector> for Vector {
    type Output = Vector;
    fn mul(self, o: Vector) -> Vector {
        Vector::new(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}
impl Div<f64> for Vector {
    type Output = Vector;
    fn div(self, s: f64) -> Vector {
        Vector::new(self.x / s, self.y / s, self.z / s)
    }
}
impl Div<Vector> for Vector {
    type Output = Vector;
    fn div(self, o: Vector) -> Vector {
        Vector::new(self.x / o.x, self.y / o.y, self.z / o.z)
    }
}
impl Neg for Vector {
    type Output = Vector;
    fn neg(self) -> Vector {
        Vector::new(-self.x, -self.y, -self.z)
    }
}

/// `FRotator`: degrees. Pitch is about Y (positive looks up), Yaw about Z
/// (positive turns right, +X toward +Y), Roll about X.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rotator {
    pub pitch: f64,
    pub yaw: f64,
    pub roll: f64,
}

impl Rotator {
    pub const ZERO: Rotator = Rotator::new(0.0, 0.0, 0.0);

    pub const fn new(pitch: f64, yaw: f64, roll: f64) -> Self {
        Self { pitch, yaw, roll }
    }
    /// `FRotator::Vector()`: the forward direction.
    pub fn vector(self) -> Vector {
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        Vector::new(cp * cy, cp * sy, sp)
    }
    /// `FRotator::Quaternion()`.
    pub fn quaternion(self) -> Quat {
        let (sp, cp) = (self.pitch.to_radians() * 0.5).sin_cos();
        let (sy, cy) = (self.yaw.to_radians() * 0.5).sin_cos();
        let (sr, cr) = (self.roll.to_radians() * 0.5).sin_cos();
        Quat {
            x: cr * sp * sy - sr * cp * cy,
            y: -cr * sp * cy - sr * cp * sy,
            z: cr * cp * sy - sr * sp * cy,
            w: cr * cp * cy + sr * sp * sy,
        }
    }
    /// Parses `"pitch,yaw,roll"`.
    pub fn parse(s: &str) -> Option<Rotator> {
        Vector::parse(s).map(|v| Rotator::new(v.x, v.y, v.z))
    }
    /// Maps an angle to (-180, 180], as `FRotator::NormalizeAxis`.
    pub fn normalize_axis(mut a: f64) -> f64 {
        a %= 360.0;
        if a > 180.0 {
            a -= 360.0;
        } else if a <= -180.0 {
            a += 360.0;
        }
        a
    }
}

/// `FQuat`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub w: f64,
}

impl Default for Quat {
    fn default() -> Self {
        Quat::IDENTITY
    }
}

impl Quat {
    pub const IDENTITY: Quat = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    pub fn rotate_vector(self, v: Vector) -> Vector {
        let q = Vector::new(self.x, self.y, self.z);
        let t = q.cross(v) * 2.0;
        v + t * self.w + q.cross(t)
    }
    pub fn inverse(self) -> Quat {
        Quat {
            x: -self.x,
            y: -self.y,
            z: -self.z,
            w: self.w,
        }
    }
    pub fn normalized(self) -> Quat {
        let n = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if n < 1e-12 {
            return Quat::IDENTITY;
        }
        Quat {
            x: self.x / n,
            y: self.y / n,
            z: self.z / n,
            w: self.w / n,
        }
    }
    /// `FQuat::Rotator()`, including its gimbal-lock handling.
    pub fn rotator(self) -> Rotator {
        let Quat { x, y, z, w } = self;
        let singularity = z * x - w * y;
        let yaw_y = 2.0 * (w * z + x * y);
        let yaw_x = 1.0 - 2.0 * (y * y + z * z);
        const THRESHOLD: f64 = 0.4999995;
        let yaw = yaw_y.atan2(yaw_x).to_degrees();
        if singularity < -THRESHOLD {
            let roll = Rotator::normalize_axis(-yaw - 2.0 * x.atan2(w).to_degrees());
            Rotator::new(-90.0, yaw, roll)
        } else if singularity > THRESHOLD {
            let roll = Rotator::normalize_axis(yaw - 2.0 * x.atan2(w).to_degrees());
            Rotator::new(90.0, yaw, roll)
        } else {
            let pitch = (2.0 * singularity).asin().to_degrees();
            let roll = (-2.0 * (w * x + y * z))
                .atan2(1.0 - 2.0 * (x * x + y * y))
                .to_degrees();
            Rotator::new(pitch, yaw, roll)
        }
    }
}

/// Hamilton product: `a * b` applies `b` first, then `a` (same as `FQuat`).
impl Mul for Quat {
    type Output = Quat;
    fn mul(self, b: Quat) -> Quat {
        let a = self;
        Quat {
            x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
            w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        }
    }
}

/// `FTransform`: scale, then rotate, then translate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub rotation: Quat,
    pub translation: Vector,
    pub scale: Vector,
}

impl Default for Transform {
    fn default() -> Self {
        Transform::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        rotation: Quat::IDENTITY,
        translation: Vector::ZERO,
        scale: Vector::ONE,
    };

    pub fn new(rotation: Rotator, translation: Vector, scale: Vector) -> Self {
        Self {
            rotation: rotation.quaternion(),
            translation,
            scale,
        }
    }
    pub fn from_location(translation: Vector) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }
    /// `FTransform::TransformPosition`.
    pub fn transform_position(&self, p: Vector) -> Vector {
        self.rotation.rotate_vector(p * self.scale) + self.translation
    }
    /// `self * parent` in Unreal's order: apply `self` first, then `parent`.
    /// (Like `FTransform`, this is exact only when no shear would result.)
    pub fn compose(&self, parent: &Transform) -> Transform {
        Transform {
            rotation: (parent.rotation * self.rotation).normalized(),
            translation: parent.transform_position(self.translation),
            scale: self.scale * parent.scale,
        }
    }
    /// `FTransform::GetRelativeTransform`: the `r` such that `r.compose(parent) == self`.
    pub fn relative_to(&self, parent: &Transform) -> Transform {
        let inv = parent.rotation.inverse();
        Transform {
            rotation: (inv * self.rotation).normalized(),
            translation: inv.rotate_vector(self.translation - parent.translation) / parent.scale,
            scale: self.scale / parent.scale,
        }
    }
}

/// A reflected property value (a small stand-in for `FProperty` payloads).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Vector(Vector),
}

impl Value {
    /// Best-effort parse of script text: bool, int, float, `x,y,z`, else string.
    pub fn parse(s: &str) -> Value {
        match s {
            "true" => return Value::Bool(true),
            "false" => return Value::Bool(false),
            _ => {}
        }
        if let Ok(i) = s.parse::<i64>() {
            return Value::Int(i);
        }
        if let Ok(f) = s.parse::<f64>() {
            return Value::Float(f);
        }
        match Vector::parse(s) {
            Some(v) => Value::Vector(v),
            None => Value::Str(s.to_string()),
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(f) => Some(*f),
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }
    pub fn to_json(&self) -> String {
        match self {
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => num(*f),
            Value::Str(s) => json_str(s),
            Value::Vector(v) => v.to_json(),
        }
    }
}

/// Formats a number for JSON: rounded to 1e-4, non-finite becomes `null`.
pub fn num(f: f64) -> String {
    if !f.is_finite() {
        return "null".to_string();
    }
    let r = (f * 1e4).round() / 1e4;
    if r == 0.0 {
        "0".to_string()
    } else {
        format!("{r}")
    }
}

pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Value {
    /// Converts a JSON value: numbers, booleans, strings, and `[x,y,z]` arrays.
    pub fn from_json(json: &Json) -> Option<Value> {
        match json {
            Json::Bool(b) => Some(Value::Bool(*b)),
            Json::Num(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(Value::Int(*n as i64)),
            Json::Num(n) => Some(Value::Float(*n)),
            Json::Str(s) => Some(Value::Str(s.clone())),
            Json::Arr(items) => match items.as_slice() {
                [Json::Num(x), Json::Num(y), Json::Num(z)] => {
                    Some(Value::Vector(Vector::new(*x, *y, *z)))
                }
                _ => None,
            },
            Json::Null | Json::Obj(_) => None,
        }
    }
}

/// Conversion between a Rust field type and a reflected [`Value`].
pub trait PropertyType: Sized {
    fn to_value(&self) -> Value;
    fn from_value(value: &Value) -> Option<Self>;
}

impl PropertyType for f64 {
    fn to_value(&self) -> Value {
        Value::Float(*self)
    }
    fn from_value(value: &Value) -> Option<Self> {
        value.as_f64().filter(|f| f.is_finite())
    }
}
impl PropertyType for i64 {
    fn to_value(&self) -> Value {
        Value::Int(*self)
    }
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
}
impl PropertyType for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}
impl PropertyType for String {
    fn to_value(&self) -> Value {
        Value::Str(self.clone())
    }
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Str(s) => Some(s.clone()),
            Value::Int(i) => Some(i.to_string()),
            Value::Float(f) => Some(f.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Vector(_) => None,
        }
    }
}
impl PropertyType for Vector {
    fn to_value(&self) -> Value {
        Value::Vector(*self)
    }
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Vector(v) if v.x.is_finite() && v.y.is_finite() && v.z.is_finite() => Some(*v),
            _ => None,
        }
    }
}

/// A parsed JSON document. Objects keep their key order.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// Parses one JSON document. Nesting deeper than 128 levels is rejected.
    pub fn parse(text: &str) -> Result<Json, String> {
        let mut parser = JsonParser { text, pos: 0 };
        let value = parser.value(0)?;
        parser.skip_ws();
        if parser.pos != text.len() {
            return Err(parser.error("unexpected trailing characters"));
        }
        Ok(value)
    }
    pub fn str(s: impl Into<String>) -> Json {
        Json::Str(s.into())
    }
    pub fn obj(pairs: Vec<(&str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    /// Looks up a key of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&[(String, Json)]> {
        match self {
            Json::Obj(pairs) => Some(pairs),
            _ => None,
        }
    }
}

/// Compact serialization.
impl std::fmt::Display for Json {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(b) => write!(f, "{b}"),
            Json::Num(n) if n.is_finite() => write!(f, "{n}"),
            Json::Num(_) => f.write_str("null"),
            Json::Str(s) => f.write_str(&json_str(s)),
            Json::Arr(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Json::Obj(pairs) => {
                f.write_str("{")?;
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{}:{v}", json_str(k))?;
                }
                f.write_str("}")
            }
        }
    }
}

struct JsonParser<'a> {
    text: &'a str,
    pos: usize,
}

impl JsonParser<'_> {
    const MAX_DEPTH: usize = 128;

    fn error(&self, message: &str) -> String {
        format!("invalid JSON at byte {}: {message}", self.pos)
    }
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }
    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected '{}'", byte as char)))
        }
    }
    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.text[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error("unexpected token"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > Self::MAX_DEPTH {
            return Err(self.error("nesting too deep"));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.literal("null", Json::Null),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'"') => self.string().map(Json::Str),
            Some(b'[') => self.array(depth),
            Some(b'{') => self.object(depth),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("unexpected character")),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while matches!(
            self.peek(),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.pos += 1;
        }
        match self.text[start..self.pos].parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Json::Num(n)),
            _ => {
                self.pos = start;
                Err(self.error("invalid number"))
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self
            .text
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("truncated \\u escape"))?;
        let code = u32::from_str_radix(digits, 16).map_err(|_| self.error("invalid \\u escape"))?;
        self.pos += 4;
        Ok(code)
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.pos..];
            let Some(c) = rest.chars().next() else {
                return Err(self.error("unterminated string"));
            };
            self.pos += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escape) = self.peek() else {
                        return Err(self.error("unterminated string"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.unicode_escape()?),
                        _ => return Err(self.error("invalid escape")),
                    }
                }
                c if (c as u32) < 0x20 => return Err(self.error("control character in string")),
                c => out.push(c),
            }
        }
    }

    fn unicode_escape(&mut self) -> Result<char, String> {
        let high = self.hex4()?;
        let code = if (0xD800..0xDC00).contains(&high) {
            if !self.text[self.pos..].starts_with("\\u") {
                return Err(self.error("unpaired surrogate"));
            }
            self.pos += 2;
            let low = self.hex4()?;
            if !(0xDC00..0xE000).contains(&low) {
                return Err(self.error("unpaired surrogate"));
            }
            0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00)
        } else {
            high
        };
        char::from_u32(code).ok_or_else(|| self.error("invalid code point"))
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut pairs = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            self.expect(b':')?;
            pairs.push((key, self.value(depth + 1)?));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }
}

#[cfg(test)]
mod json_tests {
    use super::*;

    #[test]
    fn parses_nested_documents_and_round_trips() {
        let text = r#"{"a":[1,-2.5,true,null],"b":{"c":"x\ny \u00e9 \ud83d\ude00"},"d":1e3}"#;
        let doc = Json::parse(text).unwrap();
        assert_eq!(doc.get("d").and_then(Json::as_f64), Some(1000.0));
        assert_eq!(
            doc.get("b").and_then(|b| b.get("c")).and_then(Json::as_str),
            Some("x\ny é 😀")
        );
        assert_eq!(Json::parse(&doc.to_string()).unwrap(), doc);
    }

    #[test]
    fn rejects_malformed_input() {
        for bad in [
            "",
            "{",
            "[1,]",
            "{\"a\"}",
            "nul",
            "1 2",
            "\"abc",
            "\"\\x\"",
            "\"\\ud800\"",
            "--1",
            "{\"a\":1,}",
            "\"a\u{1}b\"",
        ] {
            assert!(Json::parse(bad).is_err(), "accepted {bad:?}");
        }
        let deep = "[".repeat(100_000);
        assert!(Json::parse(&deep).is_err());
    }

    #[test]
    fn values_convert_from_json() {
        let v = |s: &str| Value::from_json(&Json::parse(s).unwrap());
        assert_eq!(v("3"), Some(Value::Int(3)));
        assert_eq!(v("3.5"), Some(Value::Float(3.5)));
        assert_eq!(
            v("[1,2,3]"),
            Some(Value::Vector(Vector::new(1.0, 2.0, 3.0)))
        );
        assert_eq!(v("[1,2]"), None);
        assert_eq!(f64::from_value(&Value::Int(2)), Some(2.0));
        assert_eq!(String::from_value(&Value::Int(2)), Some("2".to_string()));
        assert_eq!(bool::from_value(&Value::Int(1)), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vector, b: Vector) -> bool {
        a.equals(b, 1e-9)
    }

    #[test]
    fn yaw_turns_forward_toward_right() {
        let q = Rotator::new(0.0, 90.0, 0.0).quaternion();
        assert!(close(q.rotate_vector(Vector::FORWARD), Vector::RIGHT));
        assert!(close(Rotator::new(0.0, 90.0, 0.0).vector(), Vector::RIGHT));
    }

    #[test]
    fn positive_pitch_looks_up() {
        let r = Rotator::new(90.0, 0.0, 0.0);
        assert!(close(
            r.quaternion().rotate_vector(Vector::FORWARD),
            Vector::UP
        ));
        assert!(close(r.vector(), Vector::UP));
    }

    #[test]
    fn positive_roll_tilts_right_side_down() {
        // Left-handed: rolling clockwise (seen from behind) sends +Y toward -Z.
        let q = Rotator::new(0.0, 0.0, 90.0).quaternion();
        assert!(close(
            q.rotate_vector(Vector::RIGHT),
            Vector::new(0.0, 0.0, -1.0)
        ));
    }

    #[test]
    fn rotator_quat_round_trip() {
        for r in [
            Rotator::new(10.0, 20.0, 30.0),
            Rotator::new(-45.0, 170.0, -120.0),
            Rotator::new(89.0, -10.0, 5.0),
        ] {
            let back = r.quaternion().rotator();
            assert!((back.pitch - r.pitch).abs() < 1e-6, "{back:?} vs {r:?}");
            assert!((back.yaw - r.yaw).abs() < 1e-6, "{back:?} vs {r:?}");
            assert!((back.roll - r.roll).abs() < 1e-6, "{back:?} vs {r:?}");
        }
    }

    #[test]
    fn forward_vector_matches_quaternion() {
        let r = Rotator::new(33.0, -71.0, 12.0);
        assert!(close(
            r.vector(),
            r.quaternion().rotate_vector(Vector::FORWARD)
        ));
    }

    #[test]
    fn compose_applies_child_then_parent() {
        let parent = Transform::new(
            Rotator::new(0.0, 90.0, 0.0),
            Vector::new(100.0, 0.0, 0.0),
            Vector::new(2.0, 2.0, 2.0),
        );
        let child = Transform::from_location(Vector::new(10.0, 0.0, 0.0));
        let world = child.compose(&parent);
        assert!(close(world.translation, Vector::new(100.0, 20.0, 0.0)));
        let rel = world.relative_to(&parent);
        assert!(close(rel.translation, child.translation));
        assert!(close(rel.scale, child.scale));
    }

    #[test]
    fn value_parsing() {
        assert_eq!(Value::parse("true"), Value::Bool(true));
        assert_eq!(Value::parse("3"), Value::Int(3));
        assert_eq!(Value::parse("1.5"), Value::Float(1.5));
        assert_eq!(
            Value::parse("1,2,3"),
            Value::Vector(Vector::new(1.0, 2.0, 3.0))
        );
        assert_eq!(Value::parse("Hero"), Value::Str("Hero".into()));
    }
}

//! The text reader for lobby ranks: the same on Windows and Linux, made for the scoreboard of THE FINALS.
//! Two small neural networks (about 0.2 MB together, assets/reader.bin): the first finds the pieces of text in the picture,
//! the second reads each piece letter by letter. They were trained by us with free fonts, made-up scoreboards and the
//! names on Embark's public ranked boards (tools/reader). Everything runs here in plain Rust on the processor: no
//! library, no download, nothing leaves this computer.

/// (left, top, width, height, text) in pixels of the picture
pub type Word = (f32, f32, f32, f32, String);

/// Channels x height x width, one after the other
#[derive(Clone, Default)]
struct Map {
    c: usize,
    h: usize,
    w: usize,
    v: Vec<f32>,
}

impl Map {
    fn new(c: usize, h: usize, w: usize) -> Map {
        Map { c, h, w, v: vec![0.0; c * h * w] }
    }
    fn plane(&self, c: usize) -> &[f32] {
        &self.v[c * self.h * self.w..(c + 1) * self.h * self.w]
    }
}

struct Conv {
    out: usize,
    /// inputs for each output: all of them, or 1 (every channel on its own)
    ins: usize,
    kh: usize,
    kw: usize,
    w: Vec<f32>,
    bias: Vec<f32>,
}

pub struct Reader {
    find: Vec<Conv>,
    read: Vec<Conv>,
}

/// dst += src * k. Written so that the compiler turns it into 8 numbers at a time.
#[inline(always)]
fn add(dst: &mut [f32], src: &[f32], k: f32) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d += s * k;
    }
}

/// a * b + c, in one step where the processor can (`F`)
#[inline(always)]
fn ma<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    if F { a.mul_add(b, c) } else { a * b + c }
}

/// dst += a whole 3 x 3 filter at once: three lines, three neighbours each
#[inline(always)]
fn add9<const F: bool>(dst: &mut [f32], r: [&[f32]; 3], g: usize, k: &[f32]) {
    let n = dst.len();
    let (a, b, c) = (&r[0][..n + 2 * g], &r[1][..n + 2 * g], &r[2][..n + 2 * g]);
    let (a0, a1, a2) = (&a[..n], &a[g..][..n], &a[2 * g..][..n]);
    let (b0, b1, b2) = (&b[..n], &b[g..][..n], &b[2 * g..][..n]);
    let (c0, c1, c2) = (&c[..n], &c[g..][..n], &c[2 * g..][..n]);
    for i in 0..n {
        let x = ma::<F>(a2[i], k[2], ma::<F>(a1[i], k[1], a0[i] * k[0]));
        let y = ma::<F>(b2[i], k[5], ma::<F>(b1[i], k[4], b0[i] * k[3]));
        let z = ma::<F>(c2[i], k[8], ma::<F>(c1[i], k[7], c0[i] * k[6]));
        dst[i] += x + y + z;
    }
}

/// One layer. Line by line, so the numbers stay in the processor's fastest memory.
/// `x` already has its border (see `conv`).
#[inline(always)]
fn conv_any<const F: bool>(x: &Map, c: &Conv, stride: usize, gap: usize, out: &mut [f32], oh: usize, ow: usize) {
    let alone = c.ins == 1 && x.c > 1;
    let mut line = vec![0.0f32; ow];
    for (o, plane) in out.chunks_exact_mut(oh * ow).enumerate() {
        for (y, dst) in plane.chunks_exact_mut(ow).enumerate() {
            dst.fill(c.bias[o]);
            for i in 0..c.ins {
                let src = x.plane(if alone { o } else { i });
                if stride == 1 && c.kw == 3 && c.kh == 3 {
                    let at = |ky: usize| &src[(y + gap * ky) * x.w..][..x.w];
                    add9::<F>(dst, [at(0), at(1), at(2)], gap, &c.w[(o * c.ins + i) * 9..][..9]);
                    continue;
                }
                for ky in 0..c.kh {
                    let row = &src[(y * stride + gap * ky) * x.w..][..x.w];
                    let k = &c.w[((o * c.ins + i) * c.kh + ky) * c.kw..][..c.kw];
                    if stride == 1 {
                        for (kx, k) in k.iter().enumerate() {
                            add(dst, &row[gap * kx..], *k);
                        }
                    } else {
                        for (kx, k) in k.iter().enumerate() {
                            // every second pixel is used: those are laid out next to each other first
                            for (d, s) in line.iter_mut().zip(row[gap * kx..].iter().step_by(stride)) {
                                *d = *s;
                            }
                            add(dst, &line, *k);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn conv_avx(x: &Map, c: &Conv, stride: usize, gap: usize, out: &mut [f32], oh: usize, ow: usize) {
    conv_any::<true>(x, c, stride, gap, out, oh, ow)
}

/// Every layer that mixes its inputs, which is nearly all of the work. 48 pixels at once stay in the processor's registers until every
/// input was added, and the lines they need lie next to each other in its fastest memory (with a stride of 2: first every second pixel,
/// then the others, sorted once for all outputs). The same numbers as `conv_any`, several times faster.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn conv_fast(x: &Map, c: &Conv, stride: usize, gap: usize, out: &mut [f32], oh: usize, ow: usize) {
    use std::arch::x86_64::*;
    const N: usize = 48;
    assert!(x.c == c.ins && x.v.len() == x.c * x.h * x.w && (stride == 1 || stride == 2 && gap == 1));
    // a narrow line gets a few pixels too many, which are thrown away
    let wide = ow.max(N);
    let half = x.w.div_ceil(2).max(wide + c.kw / 2);
    let line = if stride == 1 { x.w.max(wide + gap * (c.kw - 1)) } else { 2 * half };
    let mut near = vec![0.0f32; c.ins * c.kh * line];
    let mut spare = vec![0.0f32; if ow < N { N } else { 0 }];
    let from: Vec<usize> = (0..c.ins * c.kh * c.kw).map(|t| {
        let (l, kx) = (t / c.kw, t % c.kw);
        l * line + if stride == 1 { gap * kx } else { kx / 2 + if kx % 2 == 1 { half } else { 0 } }
    }).collect();
    assert!(from.iter().all(|f| f + wide <= near.len()) && c.w.len() >= out.len() / (oh * ow) * from.len());
    for y in 0..oh {
        for (l, to) in near.chunks_exact_mut(line).enumerate() {
            let row = &x.v[((l / c.kh) * x.h + y * stride + gap * (l % c.kh)) * x.w..][..x.w];
            if stride == 1 {
                to[..x.w].copy_from_slice(row);
            } else {
                let (even, odd) = to.split_at_mut(half);
                for ((p, e), o) in row.chunks_exact(2).zip(even).zip(odd) {
                    (*e, *o) = (p[0], p[1]);
                }
                if x.w % 2 == 1 {
                    to[x.w / 2] = row[x.w - 1];
                }
            }
        }
        let mut at = 0;
        loop {
            for (o, plane) in out.chunks_exact_mut(oh * ow).enumerate() {
                let mut sum = [_mm256_set1_ps(c.bias[o]); N / 8];
                for (k, f) in c.w[o * from.len()..][..from.len()].iter().zip(&from) {
                    let k = _mm256_set1_ps(*k);
                    for (j, s) in sum.iter_mut().enumerate() {
                        // SAFETY: at + N is at most `wide`, and every f + wide is inside `near` (checked above)
                        *s = _mm256_fmadd_ps(k, unsafe { _mm256_loadu_ps(near.as_ptr().add(f + at + 8 * j)) }, *s);
                    }
                }
                let to = if ow < N { &mut spare[..] } else { &mut plane[y * ow + at..][..N] };
                for (j, s) in sum.iter().enumerate() {
                    // SAFETY: `to` has N numbers, j is below N / 8
                    unsafe { _mm256_storeu_ps(to.as_mut_ptr().add(8 * j), *s) };
                }
                if ow < N {
                    plane[y * ow..][..ow].copy_from_slice(&spare[..ow]);
                }
            }
            if at + N >= wide {
                break;
            }
            at = (at + N).min(wide - N); // the last ones may be done twice
        }
    }
}

fn conv_part(x: &Map, c: &Conv, stride: usize, gap: usize, out: &mut [f32], oh: usize, ow: usize) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        if x.c == c.ins && (stride == 1 || stride == 2 && gap == 1) {
            // SAFETY: only called when the processor has both
            return unsafe { conv_fast(x, c, stride, gap, out, oh, ow) };
        }
        // SAFETY: only called when the processor has both
        return unsafe { conv_avx(x, c, stride, gap, out, oh, ow) };
    }
    conv_any::<false>(x, c, stride, gap, out, oh, ow)
}

/// How many threads read the letters. Few on purpose: the game needs the processor more, and nobody notices 50 ms on the panel
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 3).clamp(1, 4))
}

/// The picture with an empty border around it
fn border(x: &Map, (ph, pw): (usize, usize)) -> Map {
    let mut o = Map::new(x.c, x.h + 2 * ph, x.w + 2 * pw);
    for c in 0..x.c {
        for y in 0..x.h {
            o.v[(c * o.h + y + ph) * o.w + pw..][..x.w].copy_from_slice(&x.v[(c * x.h + y) * x.w..][..x.w]);
        }
    }
    o
}

fn conv(x: &Map, c: &Conv, stride: usize, pad: (usize, usize), gap: usize) -> Map {
    let bordered;
    let x = if pad == (0, 0) { x } else { bordered = border(x, pad); &bordered };
    let (oh, ow) = ((x.h - gap * (c.kh - 1) - 1) / stride + 1, (x.w - gap * (c.kw - 1) - 1) / stride + 1);
    let mut out = Map::new(c.out, oh, ow);
    conv_part(x, c, stride, gap, &mut out.v, oh, ow);
    out
}

fn relu(mut x: Map) -> Map {
    x.v.iter_mut().for_each(|v| *v = v.max(0.0));
    x
}

/// The largest of each `ph` x `pw` pixels
fn pool(x: &Map, ph: usize, pw: usize) -> Map {
    let mut o = Map::new(x.c, x.h / ph, x.w / pw);
    for c in 0..x.c {
        let p = x.plane(c);
        for y in 0..o.h {
            for i in 0..o.w {
                let mut m = f32::MIN;
                for a in 0..ph {
                    for b in 0..pw {
                        m = m.max(p[(y * ph + a) * x.w + i * pw + b]);
                    }
                }
                o.v[(c * o.h + y) * o.w + i] = m;
            }
        }
    }
    o
}

/// `x` as large as `like` (the nearest pixel), and `like` behind it
fn up_and_join(x: &Map, like: &Map) -> Map {
    let mut o = Map::new(x.c + like.c, like.h, like.w);
    for c in 0..x.c {
        for y in 0..o.h {
            let (from, to) = (y * x.h / o.h, (c * o.h + y) * o.w);
            if y > 0 && from == (y - 1) * x.h / o.h {
                o.v.copy_within(to - o.w..to, to); // the same line once more
                continue;
            }
            let row = &x.v[(c * x.h + from) * x.w..][..x.w];
            let to = &mut o.v[to..][..o.w];
            if to.len() == 2 * x.w {
                to.chunks_exact_mut(2).zip(row).for_each(|(t, v)| t.fill(*v));
            } else {
                to.iter_mut().enumerate().for_each(|(i, t)| *t = row[i * x.w / like.w]);
            }
        }
    }
    o.v[x.c * like.h * like.w..].copy_from_slice(&like.v);
    o
}

/// Every channel around 0, with the same strength: dark, bright and pale pictures look alike afterwards
fn even(x: &mut Map) {
    let n = x.h * x.w;
    for p in x.v.chunks_exact_mut(n) {
        let mean = p.iter().sum::<f32>() / n as f32;
        let var = p.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n as f32;
        let k = 1.0 / (var.sqrt() + 8.0);
        p.iter_mut().for_each(|v| *v = (*v - mean) * k);
    }
}

/// What the networks look at: the darkest of the three colors (white letters stand out on every colored panel) and the brightness.
fn two(px: &[u8], w: usize, h: usize) -> Map {
    let mut m = Map::new(2, h, w);
    let (a, b) = m.v.split_at_mut(w * h);
    for ((p, a), b) in px.chunks_exact(4).zip(a).zip(b) {
        *a = p[0].min(p[1]).min(p[2]) as f32;
        *b = p[2] as f32 * 0.299 + p[1] as f32 * 0.587 + p[0] as f32 * 0.114;
    }
    m
}

/// The part (x0, y0, x1, y1) of a picture as `w` x `h`. Smaller: the average of what falls into each new pixel. Larger: in between.
fn cut(x: &Map, (x0, y0, x1, y1): (f32, f32, f32, f32), w: usize, h: usize) -> Map {
    let steps = |a: f32, b: f32, n: usize, size: usize| -> Vec<Vec<(usize, f32)>> {
        let k = (b - a) / n as f32;
        (0..n)
            .map(|i| {
                let mid = a + (i as f32 + 0.5) * k - 0.5;
                let r = k.max(1.0);
                let mut v: Vec<(usize, f32)> = vec![];
                let mut sum = 0.0;
                for s in (mid - r).ceil() as i32..=(mid + r).floor() as i32 {
                    let t = 1.0 - (s as f32 - mid).abs() / r;
                    if t > 0.0 {
                        v.push((s.clamp(0, size as i32 - 1) as usize, t));
                        sum += t;
                    }
                }
                v.iter_mut().for_each(|p| p.1 /= sum);
                v
            })
            .collect()
    };
    let (sx, sy) = (steps(x0, x1, w, x.w), steps(y0, y1, h, x.h));
    let mut o = Map::new(x.c, h, w);
    let mut row = vec![0.0f32; x.w];
    let (lo, hi) = (sx.iter().flatten().map(|p| p.0).min().unwrap_or(0), sx.iter().flatten().map(|p| p.0).max().unwrap_or(0) + 1);
    for c in 0..x.c {
        let p = x.plane(c);
        for (y, ys) in sy.iter().enumerate() {
            row[lo..hi].fill(0.0);
            for &(s, k) in ys {
                add(&mut row[lo..hi], &p[s * x.w + lo..s * x.w + hi], k);
            }
            let out = &mut o.v[(c * h + y) * w..][..w];
            for (d, xs) in out.iter_mut().zip(&sx) {
                *d = xs.iter().map(|&(s, k)| row[s] * k).sum();
            }
        }
    }
    o
}

/// The box around a line can be a little off: when the letters are not clear, it is tried a bit higher and lower
const TRIES: [(f32, f32); 3] = [(0.08, 0.08), (-0.05, -0.05), (0.0, 0.3)];
/// Sure enough to stop trying. On 15 real scoreboards every player is still found at 0.7 and the first is lost at 0.6
const SURE: f32 = 0.8;

impl Reader {
    /// The one for the whole program; its networks are part of the program file.
    pub fn get() -> &'static Reader {
        static R: std::sync::OnceLock<Reader> = std::sync::OnceLock::new();
        R.get_or_init(|| Reader::load(include_bytes!("../../assets/reader.bin")).expect("reader.bin belongs to this version"))
    }

    fn load(b: &[u8]) -> Option<Reader> {
        let mut at = b.strip_prefix(b"FDR1")?;
        let mut take = |n: usize| -> Option<&[u8]> {
            let (a, r) = at.split_at_checked(n)?;
            at = r;
            Some(a)
        };
        let u = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]) as usize;
        let mut nets = vec![];
        for _ in 0..2 {
            let mut net = vec![];
            for _ in 0..u(take(2)?) {
                let s = take(8)?;
                let (out, ins, kh, kw) = (u(s), u(&s[2..]), u(&s[4..]), u(&s[6..]));
                let floats = |b: &[u8]| -> Vec<f32> { b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect() };
                let scale = floats(take(out * 4)?);
                let bias = floats(take(out * 4)?);
                let one = ins * kh * kw;
                let w = take(out * one)?.iter().enumerate().map(|(i, q)| *q as i8 as f32 * scale[i / one]).collect();
                net.push(Conv { out, ins, kh, kw, w, bias });
            }
            nets.push(net);
        }
        let read = nets.pop()?;
        Some(Reader { find: nets.pop()?, read })
    }

    /// Where text is: a map half as large as the picture, above 0 in the middle of letters
    fn map(&self, x: &Map) -> Map {
        let n = &self.find;
        let step = |x: &Map, i: usize, s: usize, d: usize| relu(conv(x, &n[i], s, (d, d), d));
        let a = step(x, 0, 2, 1);
        let b = step(&step(&a, 1, 2, 1), 2, 1, 1);
        let c = step(&step(&step(&b, 3, 2, 1), 4, 1, 2), 5, 1, 4);
        let u = step(&up_and_join(&c, &b), 6, 1, 1);
        let v = step(&up_and_join(&u, &a), 7, 1, 1);
        conv(&v, &n[8], 1, (0, 0), 1)
    }

    /// The pieces of text as (x0, x1, top and bottom of the capital letters), in pixels of `x`
    fn pieces(&self, x: &Map) -> Vec<(f32, f32, f32, f32)> {
        let m = self.map(x);
        let mut seen = vec![false; m.v.len()];
        let mut out = vec![];
        let mut todo = vec![];
        for start in 0..m.v.len() {
            if seen[start] || m.v[start] <= 0.0 {
                continue;
            }
            let (mut x0, mut x1, mut n) = (usize::MAX, 0, 0usize);
            let mut rows: std::collections::BTreeMap<usize, usize> = Default::default();
            seen[start] = true;
            todo.push(start);
            while let Some(i) = todo.pop() {
                let (y, c) = (i / m.w, i % m.w);
                (x0, x1, n) = (x0.min(c), x1.max(c), n + 1);
                *rows.entry(y).or_default() += 1;
                let mut look = |j: usize| {
                    if !seen[j] && m.v[j] > 0.0 {
                        seen[j] = true;
                        todo.push(j);
                    }
                };
                if c > 0 { look(i - 1) }
                if c + 1 < m.w { look(i + 1) }
                if y > 0 { look(i - m.w) }
                if y + 1 < m.h { look(i + m.w) }
            }
            if n < 4 {
                continue;
            }
            // How sure the map is of every row, along the whole piece: that gives the height to a part of a step
            let (a, b) = (rows.keys().next().map_or(0, |r| r.saturating_sub(1)), rows.keys().last().map_or(0, |r| (r + 2).min(m.h)));
            let sure: Vec<(f32, f32)> = (a..b)
                .map(|y| (y as f32 + 0.5, m.v[y * m.w + x0..=y * m.w + x1].iter().map(|v| 1.0 / (1.0 + (-v).exp())).sum::<f32>()))
                .collect();
            let most = sure.iter().fold(0.0, |k: f32, r| k.max(r.1)).max(1e-6);
            let all: f32 = sure.iter().map(|r| r.1 / most).sum();
            let mid = sure.iter().map(|r| r.0 * r.1 / most).sum::<f32>() / all * 2.0;
            let (y0, y1) = (mid - all, mid + all);
            // the map shows the middle 56 % of a letter's height (tools/reader/train_find.py)
            let h = (y1 - y0) / 0.56;
            out.push((x0 as f32 * 2.0, (x1 + 1) as f32 * 2.0, mid - h / 2.0, mid + h / 2.0));
        }
        // Letters with an underscore or a narrow space between them come as two pieces: one line again
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lines: Vec<(f32, f32, f32, f32)> = vec![];
        for p in out {
            let same = lines.iter_mut().rev().find(|l| {
                let h = (l.3 - l.2).max(p.3 - p.2);
                p.0 - l.1 < 0.9 * h && p.0 > l.0 && (p.2 + p.3 - l.2 - l.3).abs() < 0.7 * h && (p.3 - p.2).min(l.3 - l.2) > 0.6 * h
            });
            match same {
                // the longer one knows the height better
                Some(l) => {
                    let (a, b) = (l.1 - l.0, p.1 - p.0);
                    let mix = |x: f32, y: f32| (x * a + y * b) / (a + b);
                    *l = (l.0, l.1.max(p.1), mix(l.2, p.2), mix(l.3, p.3));
                }
                None => lines.push(p),
            }
        }
        lines
    }

    /// One piece, 32 pixels high: its letters
    fn letters(&self, mut x: Map) -> (String, f32) {
        even(&mut x);
        let n = &self.read;
        let x = pool(&relu(conv(&x, &n[0], 1, (1, 1), 1)), 2, 2);
        let x = relu(conv(&relu(conv(&x, &n[1], 1, (1, 1), 1)), &n[2], 1, (1, 1), 1));
        let x = pool(&x, 2, 1);
        let x = relu(conv(&relu(conv(&x, &n[3], 1, (1, 1), 1)), &n[4], 1, (1, 1), 1));
        let mut x = relu(conv(&pool(&x, 2, 1), &n[5], 1, (0, 0), 1));
        for (i, gap) in [1, 2, 4, 1].into_iter().enumerate() {
            let y = relu(conv(&x, &n[6 + 2 * i], 1, (0, 2 * gap), gap));
            let y = conv(&y, &n[7 + 2 * i], 1, (0, 0), 1);
            add(&mut x.v, &y.v, 1.0);
            x = relu(x);
        }
        let o = conv(&x, &n[14], 1, (0, 0), 1);
        let (mut text, mut last, mut sure) = (String::new(), 0, vec![]);
        for t in 0..o.w {
            let best = (0..o.c).max_by(|a, b| o.v[a * o.w + t].total_cmp(&o.v[b * o.w + t])).unwrap_or(0);
            let top = o.v[best * o.w + t];
            sure.push(1.0 / (0..o.c).map(|c| (o.v[c * o.w + t] - top).exp()).sum::<f32>());
            // 0 is "nothing new"; the same letter twice in a row is one letter
            if best != 0 && best != last {
                text.push((31 + best as u8) as char);
            }
            last = best;
        }
        // how sure: the least certain places count
        sure.sort_by(f32::total_cmp);
        let few = (sure.len() / 10).max(1).min(sure.len());
        (text.trim().to_string(), sure[..few].iter().sum::<f32>() / few.max(1) as f32)
    }

    /// Every piece of text in a picture (4 bytes for each pixel: blue, green, red, unused). `screen_h`: how high the whole
    /// screen is, so the letters have about the same size on every monitor.
    pub fn words(&self, px: &[u8], w: usize, h: usize, screen_h: f32) -> Vec<Word> {
        if w < 16 || h < 16 || px.len() < w * h * 4 {
            return vec![];
        }
        let full = two(px, w, h);
        let k = (1080.0 / screen_h).min(1.4);
        let (sw, sh) = (((w as f32 * k) as usize / 8 * 8).max(16), ((h as f32 * k) as usize / 8 * 8).max(16));
        let mut small = cut(&full, (0.0, 0.0, w as f32, h as f32), sw, sh);
        even(&mut small);
        let (kx, ky) = (w as f32 / sw as f32, h as f32 / sh as f32);
        let list = self.pieces(&small);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let mut words: Vec<(usize, Word)> = std::thread::scope(|s| {
            let jobs: Vec<_> = (0..threads())
                .map(|_| {
                    s.spawn(|| {
                        crate::system::step_back();
                        let mut mine = vec![];
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(&(x0, x1, y0, y1)) = list.get(i) else { return mine };
                            let (x0, x1, y0, y1) = (x0 * kx, x1 * kx, y0 * ky, y1 * ky);
                            let cap = y1 - y0;
                            // one letter or digit on its own says nothing about a name
                            if x1 - x0 < cap * 1.2 {
                                continue;
                            }
                            let mut best = (String::new(), -1.0);
                            for (up, down) in TRIES {
                                let (y0, y1) = (y0 - cap * up, y1 + cap * down);
                                let cap = y1 - y0;
                            // the same margins as in training
                            let part = (x0 - cap * 0.35, y0 - cap * 0.42, x1 + cap * 0.35, y1 + cap * 0.42);
                            let wide = ((part.2 - part.0) * 32.0 / (part.3 - part.1)).round().clamp(16.0, 1600.0) as usize;
                                let got = self.letters(cut(&full, part, wide.div_ceil(4) * 4, 32));
                                if got.1 > best.1 {
                                    best = got;
                                }
                                // the team's name or a single letter: nobody is looked up with it, so once is enough
                                let name = best.0.len() > 2 && (best.0.contains(|c: char| c == '#' || c.is_ascii_digit()) || !best.0.contains(' '));
                                if best.1 > SURE || !name {
                                    break;
                                }
                            }
                            let text = best.0;
                            if !text.is_empty() {
                                mine.push((i, (x0, y0, x1 - x0, cap, text)));
                            }
                        }
                    })
                })
                .collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
        });
        words.sort_by_key(|w| w.0);
        words.into_iter().map(|w| w.1).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{embark_ids, rows_from_words};

    /// (blue, green, red, unused) pixels of a P5 or P6 picture, its width and height
    fn picture(raw: &[u8]) -> (Vec<u8>, usize, usize) {
        let head: Vec<&[u8]> = raw.splitn(4, |b| *b == b'\n').collect();
        let size: Vec<usize> = String::from_utf8_lossy(head[1]).split(' ').map(|x| x.parse().unwrap()).collect();
        let n = if head[0] == b"P5" { 1 } else { 3 };
        (head[3].chunks_exact(n).flat_map(|p| [p[n - 1], p[n / 2], p[0], 255]).collect(), size[0], size[1])
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn the_fast_way_gives_the_same_numbers() {
        if !(std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")) {
            return;
        }
        let some = |n: usize| -> Vec<f32> { (0..n).map(|i| ((i * 7919 + 13) % 1009) as f32 / 300.0 - 1.6).collect() };
        for (ins, outs, oh, ow, gap, stride, kh, kw) in [(2, 3, 5, 48, 1, 1, 3, 3), (5, 4, 7, 61, 1, 1, 3, 3), (3, 2, 9, 97, 2, 1, 3, 3), (4, 1, 6, 150, 4, 1, 3, 3),
            (2, 3, 5, 60, 1, 2, 3, 3), (2, 3, 5, 7, 1, 2, 3, 3), (6, 2, 1, 5, 1, 1, 4, 1), (6, 5, 1, 90, 1, 1, 1, 1), (3, 2, 4, 1, 1, 1, 3, 3)] {
            for odd in [0, 1] {
                let (h, w) = ((oh - 1) * stride + gap * (kh - 1) + 1, (ow - 1) * stride + gap * (kw - 1) + 1 + odd * (stride - 1));
                let x = Map { v: some(ins * h * w), ..Map::new(ins, h, w) };
                let c = Conv { out: outs, ins, kh, kw, w: some(outs * ins * kh * kw), bias: some(outs) };
                let (mut a, mut b) = (vec![0.0; outs * oh * ow], vec![9.0; outs * oh * ow]);
                conv_any::<false>(&x, &c, stride, gap, &mut a, oh, ow);
                unsafe { conv_fast(&x, &c, stride, gap, &mut b, oh, ow) };
                assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-3), "{ins} {outs} {oh} {ow} {gap} {stride} {kh} {kw} {odd}");
            }
        }
    }

    #[test]
    fn reads_a_scoreboard() {
        let (px, w, h) = picture(include_bytes!("../../tools/reader/board.pgm"));
        let rows = rows_from_words(&Reader::get().words(&px, w, h, 1440.0));
        let ids = embark_ids(&rows);
        for id in ["moh4mm3d#3133", "Hyperion#6397", "1998FPS#4216"] {
            let (n, d) = id.split_once('#').unwrap();
            assert!(ids.iter().any(|(a, b)| *a == crate::scan::norm(n) && b == d), "{id} not in {rows:?}");
        }
    }

    /// With a contract the whole scoreboard stands somewhere else: here the middle of the screen goes right through the names
    #[test]
    fn reads_a_scoreboard_that_moved() {
        let (part, pw, ph) = picture(include_bytes!("../../tools/reader/board.pgm"));
        let (w, h) = (2432, 700);
        for x in [300, 1080, 1700, 1080] {
            let mut px = vec![40u8; w * h * 4];
            for (y, line) in part.chunks_exact(pw * 4).enumerate() {
                px[((y + 200) * w + x) * 4..][..pw * 4].copy_from_slice(line);
            }
            assert!(ph + 200 < h);
            let ids = embark_ids(&crate::scan::read_board(&px, w, h, 1440));
            for id in ["moh4mm3d#3133", "Hyperion#6397", "1998FPS#4216"] {
                let (n, d) = id.split_once('#').unwrap();
                assert!(ids.iter().any(|(a, b)| *a == crate::scan::norm(n) && b == d), "{id} at {x} not in {ids:?}");
            }
        }
    }

    /// Any picture is fine, also a tiny, empty or odd one
    #[test]
    fn never_stops_the_app() {
        let r = Reader::get();
        for (w, h) in [(0, 0), (1, 1), (16, 16), (17, 1000), (1000, 17), (333, 77), (640, 361)] {
            for seed in 0..3u32 {
                let mut x = seed.wrapping_mul(7919) + 1;
                let px: Vec<u8> = (0..w * h * 4).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; if seed == 0 { 0 } else { x as u8 } }).collect();
                for screen in [100.0, 720.0, 2160.0] {
                    r.words(&px, w, h, screen);
                }
            }
        }
        assert!(r.words(&[0; 10], 100, 100, 1080.0).is_empty());
    }

    /// How long one reading takes, by part: cargo test --release how_long -- --ignored --nocapture
    #[test]
    #[ignore]
    fn how_long() {
        let (part, pw, _) = picture(include_bytes!("../../tools/reader/board.pgm"));
        let (w, h) = (1024, 1296);
        let mut px = vec![40u8; w * h * 4];
        for (y, line) in part.chunks_exact(pw * 4).enumerate() {
            for at in [100, 500, 900] {
                px[((y + at) * w + 200) * 4..][..pw * 4].copy_from_slice(line);
            }
        }
        let r = Reader::get();
        r.words(&px, w, h, 1440.0);
        let t = std::time::Instant::now();
        let n = (0..5).map(|_| r.words(&px, w, h, 1440.0).len()).max();
        println!("one reading: {} ms, {n:?} words", t.elapsed().as_millis() / 5);
        let full = two(&px, w, h);
        let t = std::time::Instant::now();
        let small = cut(&full, (0.0, 0.0, w as f32, h as f32), 768, 968);
        println!("smaller: {} ms", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let n = r.pieces(&small).len();
        println!("finding {n} pieces: {} ms", t.elapsed().as_millis());
    }

    /// BENCH=folder cargo test --release bench_reader -- --ignored --nocapture
    /// (whole screens b0.ppm, b1.ppm ... and truth.json with the Embark IDs in each; tools/reader/README.md)
    #[test]
    #[ignore]
    fn bench_reader() {
        let dir = std::path::PathBuf::from(std::env::var("BENCH").unwrap());
        let truth: Vec<Vec<String>> = serde_json::from_str(&std::fs::read_to_string(dir.join("truth.json")).unwrap()).unwrap();
        let (mut hit, mut all, t) = (0, 0, std::time::Instant::now());
        for (k, ids) in truth.iter().enumerate() {
            let (px, w, h) = picture(&std::fs::read(dir.join(format!("b{k}.ppm"))).unwrap());
            let (x0, y0, cw, ch) = crate::scan::crop(w as i32, h as i32);
            let part: Vec<u8> = px.chunks_exact(w * 4).skip(y0 as usize).take(ch as usize).flat_map(|l| &l[x0 as usize * 4..][..cw as usize * 4]).copied().collect();
            let rows = crate::scan::read_board(&part, cw as usize, ch as usize, h);
            let known: Vec<crate::embark::Row> = ids.iter().enumerate().map(|(i, n)| crate::embark::Row { rank: i as u32 + 1, name: n.clone(), ..Default::default() }).collect();
            let n = crate::scan::match_lines(&rows, &known, "").players.len();
            println!("b{k}: {n} of {}", ids.len());
            if std::env::var_os("SHOW").is_some() { for r in &rows { println!("      {r}") } }
            for i in ids.iter().filter(|i| crate::scan::match_lines(&rows, &[crate::embark::Row { rank: 1, name: i.to_string(), ..Default::default() }], "").players.is_empty()) { println!("   missed {i}") }
            hit += n;
            all += ids.len();
        }
        println!("{hit} of {all} players, {} ms each", t.elapsed().as_millis() / truth.len() as u128);
    }
}

"""Made-up scoreboards and lines of text for training. Everything drawn here: free fonts, real names, game-like backgrounds."""
import random, json, glob, unicodedata, numpy as np
from PIL import Image, ImageDraw, ImageFont, ImageFilter
CH = " " + "".join(chr(c) for c in range(33, 127)); IDX = {c: i + 1 for i, c in enumerate(CH)}   # 0 = CTC blank
def ascii_(s):
    s = "".join(c for c in unicodedata.normalize("NFKD", s) if not unicodedata.combining(c)); return s if all(c in IDX for c in s) and s.strip() else None
NAMES = [a for n in json.load(open("names.json")) if (a := ascii_(n))]
F = sorted(glob.glob("ttf/*.ttf"))
HELD = [f for f in F if any(k in f for k in ("saira-semi", "pt-sans-narrow", "fira-sans-condensed", "titillium"))]   # never trained on
TRAIN = [f for f in F if f not in HELD]
NARROW = [f for f in TRAIN if any(k in f for k in ("barlow", "condensed", "narrow", "archivo", "khand", "teko", "oswald", "rajdhani", "mohave", "pathway"))]
_c = {}
def font(f, s):
    if (f, s) not in _c:
        if len(_c) > 3000: _c.clear()
        _c[f, s] = ImageFont.truetype(f, s)
    return _c[f, s]
WORDS = "THE BIG SPLASH OVERDOGS LIVE WIRES MIGHTY SOCIALITES STEAMROLLERS BOUNDLESS ULTRA-RARES HIGH NOTES JET SETTERS KINGFISH POWERHOUSES RETROS SHOCK AND AWE VOGUES TOUGH SHELLS SCOREBOARD TEAM DEATHMATCH QUICK CASH WORLD TOUR RANKED POWER SHIFT Eliminations Deaths Revives Objective Combat Support Score Kills Assists Light Medium Heavy Ping Mute Report Spectate Leave match Round Final".split()
def text():
    r = random.random(); n = random.choice(NAMES)
    if random.random() < .5: n = n.upper()
    if r < .38: return n + "#" + "%04d" % random.randrange(10000)
    if r < .50: return n
    if r < .60: return "#" + "%04d" % random.randrange(10000)
    if r < .68: return "[" + "".join(random.choices("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", k=random.randint(1, 5))) + "]"
    if r < .76: return str(random.choice([random.randrange(40), random.randrange(400), random.randrange(20000)]))
    if r < .80: return "$" + format(random.randrange(100000), ",")
    if r < .88: return " ".join(random.choices(WORDS, k=random.randint(1, 4)))
    if r < .97: return "".join(random.choices(CH[1:], k=random.randint(1, 12), weights=[6 if c.isalnum() else 1 for c in CH[1:]]))
    return random.choice("LMHABXY0123456789")
BG = []
def backs():
    if not BG:
        L = glob.glob("/home/claude/thefinals-data/site/img/arenas/*") + [f for f in glob.glob("/home/claude/sites/*/assets/**/*.png", recursive=True) + glob.glob("/home/claude/sites/*/assets/**/*.jpg", recursive=True)]
        random.Random(1).shuffle(L)
        for f in L[:260]:
            try:
                i = Image.open(f).convert("RGB")
                if min(i.size) >= 250: i.thumbnail((1400, 1400)); BG.append(i)
            except Exception: pass
    return BG
def back(w, h):
    r = random.random()
    if r < .55 and backs():
        i = random.choice(BG); s = random.uniform(.15, 1); cw, ch = max(8, int(i.width * s)), max(8, int(i.width * s * h / w))
        if ch > i.height: ch = i.height; cw = max(8, min(i.width, int(ch * w / h)))
        x, y = random.randint(0, i.width - cw), random.randint(0, i.height - ch)
        return i.crop((x, y, x + cw, y + ch)).resize((w, h), Image.BILINEAR)
    if r < .75:
        k = random.choice([4, 8, 20, 60]); a = np.random.randint(0, 256, (max(2, k * h // w), k, 3), np.uint8); i = Image.fromarray(a).resize((w, h), Image.BICUBIC)
        return Image.blend(i, Image.new("RGB", (w, h), tuple(random.choices(range(256), k=3))), random.uniform(.2, .9))
    return Image.new("RGB", (w, h), tuple(random.choices(range(random.choice([60, 256])), k=3)))
def colour():
    "a panel's colour and a text colour that can be read on it"
    p = random.choice([(random.randrange(30),) * 3, (random.randint(110, 220), random.randrange(60), random.randrange(70)), (random.randrange(50), random.randint(40, 130), random.randint(100, 220)),
                       (random.randint(170, 250), random.randint(130, 200), random.randrange(70)), (random.randint(150, 230), random.randrange(80), random.randint(120, 200)), (random.randrange(60), random.randint(90, 190), random.randrange(110)), tuple(random.choices(range(120), k=3))])
    lum = .3 * p[0] + .59 * p[1] + .11 * p[2]
    if random.random() < .08: return tuple(random.randint(190, 255) for _ in range(3)), (random.randrange(60),) * 3
    if lum > 130 and random.random() < .5: return p, (random.randrange(40),) * 3
    v = random.randint(int(min(235, max(105, lum + 65))), 255); t = (v, v, v) if random.random() < .85 else random.choice([(255, 214, 60), (v, v, int(v * .6)), (120, 230, 255), (255, 170, 160)])
    return p, t
def two(a):
    "what the reader looks at: darkest channel and brightness"
    a = a.astype(np.float32); return np.stack([a.min(2), a[..., 0] * .299 + a[..., 1] * .587 + a[..., 2] * .114])
def line(fonts=None):
    """One cut-out line, 32 high, as the reader gets it"""
    t = text(); f = random.choice(fonts or (NARROW if random.random() < .7 else TRAIN)); s = random.choice([random.randint(11, 18), random.randint(16, 30), random.randint(24, 52)])
    fo = font(f, s); p, c = colour(); asc, desc = fo.getmetrics(); L = fo.getlength(t); sp = random.choice([0, 0, 0, random.uniform(0, .08) * s])
    pad = int(s * 1.2) + 2; w, h = int(L + sp * len(t)) + 2 * pad, asc + desc + 2 * pad
    im = Image.new("RGB", (w, h), p) if random.random() < .5 else Image.blend(back(w, h), Image.new("RGB", (w, h), p), random.uniform(.35, .97) if random.random() < .85 else random.uniform(.1, .35))
    d = ImageDraw.Draw(im); x = float(pad); y = pad; c2 = c
    if "#" in t[1:] and random.random() < .8: k = random.uniform(.35, .8); c2 = tuple(int(q * (1 - k) + a * k) for q, a in zip(p, c))
    if random.random() < .12: d.text((x + 1, y + 1), t, font=fo, fill=tuple(q // 2 for q in p))
    if sp: 
        for ch in t: d.text((x, y), ch, font=fo, fill=c); x += fo.getlength(ch) + sp
    elif c2 != c:
        a, b = t.split("#", 1); d.text((x, y), a, font=fo, fill=c); x += fo.getlength(a) + random.choice([0, 0, s * .1]); d.text((x, y), "#" + b, font=fo, fill=c2); x += fo.getlength("#" + b)
    else: d.text((x, y), t, font=fo, fill=c); x += L
    r = random.random()   # neighbours that end up in the cut-out
    if r < .12: d.rectangle((pad - s * .35, y - s * .1, x + s * .35, y + asc + desc), outline=c, width=max(1, s // 14))
    elif r < .22: q = pad - s * random.uniform(.5, 1.1); d.ellipse((q, y + s * .2, q + s * .7, y + s * .9), fill=c2 if random.random() < .5 else None, outline=c, width=max(1, s // 12))
    elif r < .30: d.line((0, y - s * .12, w, y - s * .12), fill=c2, width=max(1, s // 14))
    if random.random() < .45: im = im.filter(ImageFilter.GaussianBlur(random.uniform(.2, .035 * s)))
    # the box as the finder gives it: capitals' height with some error
    x0, y0, x1, y1 = fo.getbbox("H"); top, bot = y + y0, y + y1; H = bot - top; j = lambda a: random.uniform(-a, a) * H
    m = .42; T, B = top - H * m + j(.16), bot + H * m + j(.16); A, Z = pad - H * .35 + j(.25), x + H * .35 + j(.25)
    if B - T < 6: return line(fonts)
    W = max(16, int(round((Z - A) * 32 / (B - T) * random.uniform(.92, 1.09))))
    if W > 720: return line(fonts)
    a = np.asarray(im.transform((W, 32), Image.AFFINE, ((Z - A) / W, 0, A, 0, (B - T) / 32, T), Image.BILINEAR if (B - T) < 48 else Image.BICUBIC)).astype(np.float32)
    if random.random() < .5: a = np.clip(a + np.random.normal(0, random.uniform(1, 9), a.shape), 0, 255)
    if random.random() < .15: a = 255 - a
    return two(a).astype(np.uint8), t
def scene(fonts=None, W=960, H=640):
    """A cut of a screen: pieces of text with their boxes (x0, x1, top and bottom of the capitals)"""
    im = back(W, H); boxes = []; fs = fonts or (NARROW if random.random() < .7 else TRAIN); f = random.choice(fs); d = ImageDraw.Draw(im, "RGBA")
    def put(x, y, t, s, c, fnt=None):
        fo = font(fnt or f, s); l = fo.getlength(t); b = fo.getbbox("H")
        if x < 2 or x + l > W - 2 or y < 2 or y + s * 1.3 > H - 2: return l
        d.text((x, y), t, font=fo, fill=c); boxes.append((x, x + l, y + b[1], y + b[3])); return l
    if random.random() < .72:   # a scoreboard
        s = random.randint(9, 30); rh = int(s * random.uniform(1.55, 2.6)); x0 = random.randint(4, 260); y = random.randint(3, 120); w = random.randint(500, 900); gap = random.choice([0, 1, 2, 4])
        for t in range(random.randint(2, 4)):
            p, c = colour(); al = random.choice([255, random.randint(120, 250)])
            if random.random() < .7: put(x0 + 6, y, " ".join(random.choices(WORDS, k=random.randint(1, 3))).upper(), int(s * random.uniform(.8, 1.3)), (235, 235, 235)); put(x0 + w * .7, y, "$" + format(random.randrange(50000), ","), s, (235, 235, 235)); y += rh
            for i in range(random.randint(1, 5)):
                d.rectangle((x0, y, x0 + w, y + rh - gap), fill=(*p, al)); x = x0 + random.uniform(.2, .8) * s; ty = y + (rh - gap - s * 1.2) / 2; c2 = tuple(int(q * .45 + a * .55) for q, a in zip(p, c))
                if random.random() < .6: x += put(x, ty, random.choice("LMH"), s, c) + s * .8
                if random.random() < .5: d.ellipse((x, ty + s * .25, x + s * .75, ty + s), fill=c if random.random() < .5 else None, outline=c, width=2); x += s * random.uniform(1, 1.8)
                if random.random() < .5:
                    k = "".join(random.choices("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", k=random.randint(2, 5)))
                    if random.random() < .5: k = "[" + k + "]"; l = put(x, ty, k, s, c2)
                    else: l = put(x, ty, k, s, c2); d.rectangle((x - s * .25, ty, x + l + s * .25, ty + s * 1.2), outline=c2, width=max(1, s // 14))
                    x += l + s * random.uniform(.5, .9)
                n = random.choice(NAMES); n = n.upper() if random.random() < .5 else n; m = "#%04d" % random.randrange(10000); fo = font(f, s); l = fo.getlength(n)
                if x + l + fo.getlength(m) < W - 4 and ty > 2 and ty + s * 1.3 < H - 2:
                    b = fo.getbbox("H"); d.text((x, ty), n, font=fo, fill=c); d.text((x + l + 1, ty), m, font=fo, fill=c2); boxes.append((x, x + l + 1 + fo.getlength(m), ty + b[1], ty + b[3]))
                cx = x0 + w * .55
                while cx < x0 + w - s: put(cx, ty, str(random.randrange(40)), s, c); cx += s * random.uniform(3.6, 5)
                y += rh
            y += random.randint(0, rh)
            if y > H - rh: break
    for _ in range(random.randint(0, 8)):
        p, c = colour(); s = random.randint(9, 44); t = text(); fo = font(random.choice(TRAIN if fonts is None else fonts), s); l = fo.getlength(t); x, y = random.uniform(2, max(3, W - l - 4)), random.uniform(2, H - 1.5 * s)
        if any(a < x + l + s and z > x - s and q < y + 1.8 * s and r > y - .5 * s for a, z, q, r in boxes): continue
        if random.random() < .75: d.rectangle((x - s * .4, y - s * .2, x + l + s * .4, y + s * 1.4), fill=(*p, random.randint(170, 255)))
        else: c = (245, 245, 245); d.text((x + 1, y + 1), t, font=fo, fill=(0, 0, 0))
        b = fo.getbbox("H"); d.text((x, y), t, font=fo, fill=c); boxes.append((x, x + l, y + b[1], y + b[3]))
    if random.random() < .4: im = im.filter(ImageFilter.GaussianBlur(random.uniform(.2, .8)))
    a = np.asarray(im).astype(np.float32)
    if random.random() < .5: a = np.clip(a + np.random.normal(0, random.uniform(1, 7), a.shape), 0, 255)
    return two(a).astype(np.uint8), [b for b in boxes if b[3] - b[2] >= 5]
if __name__ == "__main__":
    import time; t = time.time(); L = [line() for _ in range(300)]; print("ms per line", (time.time() - t) / .3); t = time.time(); S = [scene() for _ in range(20)]; print("ms per scene", (time.time() - t) / .02, len(NAMES), len(BG))
    rows = [np.hstack([a[0], np.full((32, 760 - a.shape[2]), 90, np.uint8)]) for a, _ in L[:22]]; Image.fromarray(np.vstack(rows)).save("lines.png"); print([t for _, t in L[:22]])
    a, b = S[3]; i = Image.fromarray(a[1]).convert("RGB"); d = ImageDraw.Draw(i); [d.rectangle((x, p, z, q), outline=(0, 255, 0)) for x, z, p, q in b]; i.save("scene.png")

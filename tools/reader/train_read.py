import torch, pickle, glob, random, time, math, sys, numpy as np
from net import *; from gen import IDX, CH
torch.set_num_threads(int(sys.argv[2]) if len(sys.argv) > 2 else 2); torch.manual_seed(1); random.seed(1)
def load(p): return [x for f in sorted(glob.glob(p)) for x in pickle.load(open(f, "rb"))]
tr = load("d/l[0-9].pkl") + load("d/l[0-9][0-9].pkl"); te = load("d/l9[0-9][0-9].pkl"); print(len(tr), len(te))
net = Read(); print(sum(p.numel() for p in net.parameters()), "numbers")
def batch(L, aug):
    W = (max(a.shape[2] for a, _ in L) + 3) // 4 * 4; x = np.zeros((len(L), 2, 32, W), np.float32); xl = []
    for i, (a, _) in enumerate(L):
        a = a.astype(np.float32); m = a.mean((1, 2), keepdims=True); a = (a - m) / (np.sqrt(((a - m) ** 2).mean((1, 2), keepdims=True)) + 8)
        if aug:
            if random.random() < .1: a = -a
            if random.random() < .3: a = np.roll(a, random.choice([-1, 1]), 1)
            if random.random() < .3: a = a + np.random.normal(0, random.uniform(.02, .2), a.shape)
            if random.random() < .15: a = a[::-1]
        x[i, :, :, :a.shape[2]] = a; xl.append(a.shape[2] // 2)
    y = [torch.tensor([IDX[c] for c in t]) for _, t in L]; return torch.from_numpy(x), torch.tensor(xl), torch.cat(y), torch.tensor([len(t) for t in y])
def decode(o, l):
    b = o.argmax(1); r = []
    for i in range(len(b)): p = 0; s = ""; 
    return b
def greedy(o, xl):
    out = []
    for q, n in zip(o.argmax(1).tolist(), xl.tolist()):
        p = 0; s = ""
        for c in q[:n]:
            if c and c != p: s += CH[c - 1]
            p = c
        out.append(s)
    return out
def test():
    net.eval(); ok = ids = idok = 0; bad = []
    with torch.no_grad():
        for i in range(0, len(te), 50):
            L = te[i:i + 50]; x, xl, _, _ = batch(L, False)
            for (_, t), s in zip(L, greedy(net(x), xl)):
                ok += s.strip() == t; q = "#" in t[1:]; ids += q; idok += q and s.strip() == t
                if s.strip() != t: bad.append((t, s))
    net.train(); return f"whole lines {ok / len(te):.3f}  IDs {idok / max(1, ids):.3f}", random.sample(bad, min(6, len(bad)))
E_, B = int(sys.argv[1]), 48; steps = E_ * (len(tr) // B); opt = torch.optim.AdamW(net.parameters(), 3e-3, weight_decay=.01); sch = torch.optim.lr_scheduler.OneCycleLR(opt, 4e-3, total_steps=steps + 1, pct_start=.15)
n = 0; t0 = time.time(); run = 0
for e in range(E_):
    random.shuffle(tr); chunks = [sorted(tr[i:i + B * 40], key=lambda x: x[0].shape[2]) for i in range(0, len(tr), B * 40)]; bs = [c[i:i + B] for c in chunks for i in range(0, len(c) - B + 1, B)]; random.shuffle(bs)
    for L in bs:
        x, xl, y, yl = batch(L, True); o = F.log_softmax(net(x), 1).permute(2, 0, 1); loss = F.ctc_loss(o, y, xl, yl, zero_infinity=True)
        opt.zero_grad(); loss.backward(); nn.utils.clip_grad_norm_(net.parameters(), 2); opt.step(); sch.step(); n += 1; run = .98 * run + .02 * loss.item()
        if n % 250 == 0: print(n, steps, f"{run / (1 - .98 ** n):.3f}", f"{time.time() - t0:.0f}s", flush=True)
    print("epoch", e + 1, *test(), flush=True); torch.save(net.state_dict(), "read.pt")

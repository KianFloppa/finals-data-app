"""The two networks as one small file for src/reader.rs: every weight as 8 bits, one scale for each output channel, batch norm folded in."""
import torch, struct, numpy as np, sys
from net import *
def fold(c, b):
    g = b.weight / (b.running_var + b.eps).sqrt(); return c.weight * g[:, None, None, None], b.bias - b.running_mean * g
def convs(m):
    "in the order they are declared: (conv, norm or none)"
    L = list(m.modules()); out = []
    for i, x in enumerate(L):
        if isinstance(x, nn.Conv2d): out.append(fold(x, L[i + 1]) if i + 1 < len(L) and isinstance(L[i + 1], nn.BatchNorm2d) else (x.weight, x.bias))
    return out
out = bytearray(b"FDR1")
for net, f in ((Find(), sys.argv[1] if len(sys.argv)>1 else "find.pt"), (Read(), "read.pt")):
    net.load_state_dict(torch.load(f)); net.eval(); L = convs(net); out += struct.pack("<H", len(L))
    for w, b in L:
        w, b = w.detach().numpy(), b.detach().numpy(); s = np.maximum(np.abs(w).reshape(len(w), -1).max(1), 1e-8) / 127; q = np.round(w / s[:, None, None, None]).astype(np.int8)
        out += struct.pack("<4H", *w.shape) + s.astype("<f4").tobytes() + b.astype("<f4").tobytes() + q.tobytes()
open("reader.bin", "wb").write(out); print(len(out), "bytes")

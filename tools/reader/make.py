import sys, random, pickle, numpy as np, gen
k, seed, n = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]); random.seed(seed); np.random.seed(seed); held = gen.HELD if seed >= 900 else None
out = [gen.line(held) if k == "l" else gen.scene(held) for _ in range(n)]
if k == "l": pickle.dump(out, open(f"d/l{seed}.pkl", "wb"))
else: np.save(f"d/s{seed}.npy", np.stack([a for a, _ in out])); pickle.dump([b for _, b in out], open(f"d/s{seed}.pkl", "wb"))

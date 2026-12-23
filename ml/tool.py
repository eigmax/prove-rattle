"""Command line for the reference models.

  tool.py convert CHECKPOINT MODEL [POSITIONS]     write the integer model file
  tool.py input MODEL TOKENIZER PROMPT COUNT FILE  write a standard input: model, counts, prompt tokens
  tool.py run INPUT [TOKENIZER]                    run the integer model on a standard input
  tool.py text TOKENIZER PROMPT < OUTPUT           decode a program's output (16-bit tokens)
  tool.py agree CHECKPOINT MODEL TOKENIZER COUNT   compare the integer model with float32
  tool.py tables rattle|check FILE                 write or check the two tables of the sources
  tool.py vectors MODEL TOKENIZER COUNT FILE       write test vectors: count; prompt tokens; output tokens
"""

import os
import struct
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import llm  # noqa: E402

PROMPTS = ["", "Once upon a time", "Lily and Tom", "One day, a little dog", "The sun was", "There was a big red ball",
           "Mom said", "A cat named"]


def tokens_of_input(data):
    h = struct.unpack("<16I", data[:64])
    size = 64 + 4 * h[9] + h[10]
    n_prompt, count = struct.unpack("<2I", data[size:size + 8])
    prompt = list(struct.unpack("<%dH" % n_prompt, data[size + 8:size + 8 + 2 * n_prompt]))
    return data[:size], prompt, count


def tables_text():
    def rows(values):
        return "".join("    " + " ".join("%d," % v for v in values[i:i + 12]) + "\n" for i in range(0, len(values), 12))
    return ("//! The two tables of the integer transformer, written by `ml/tool.py tables`.\n\n"
            "/// EXP2[i] is 2^(-i/256) in Q16, rounded.\npub const EXP2: [i64; 256] = [\n" + rows(llm.EXP2) + "];\n\n"
            "/// SIG[i] is 1 / (1 + e^(8 - i/32)) in Q16, rounded.\npub const SIG: [i64; 513] = [\n" + rows(llm.SIG) + "];\n")


def main(argv):
    command = argv[1]
    if command == "convert":
        c, w = llm.load_checkpoint(argv[2])
        positions = int(argv[4]) if len(argv) > 4 else c.seq_len
        model = llm.convert(c, w, positions)
        open(argv[3], "wb").write(model)
        print("dim %d hidden %d layers %d heads %d kv heads %d vocabulary %d positions %d: %d bytes" % (
            c.dim, c.hidden, c.n_layers, c.n_heads, c.n_kv_heads, c.vocab, positions, len(model)))
    elif command == "input":
        model = open(argv[2], "rb").read()
        vocab = struct.unpack("<16I", model[:64])[6]
        prompt = llm.Tokenizer(argv[3], vocab).encode(argv[4])
        open(argv[6], "wb").write(llm.run_input(model, prompt, int(argv[5])))
        print("prompt tokens", prompt)
    elif command == "run":
        model, prompt, count = tokens_of_input(open(argv[2], "rb").read())
        m = llm.IntModel(model)
        out = llm.generate(m, prompt, count)
        sys.stdout.buffer.write(struct.pack("<%dH" % len(out), *out))
        if len(argv) > 3:
            sys.stderr.write(llm.Tokenizer(argv[3], m.vocab).decode(prompt[1:] + out) + "\n")
    elif command == "text":
        data = sys.stdin.buffer.read()
        out = list(struct.unpack("<%dH" % (len(data) // 2), data))
        t = llm.Tokenizer(argv[2], 512 if len(argv) < 5 else int(argv[4]))
        print(t.decode(t.encode(argv[3])[1:] + out))
    elif command == "agree":
        c, w = llm.load_checkpoint(argv[2])
        model = open(argv[3], "rb").read()
        t = llm.Tokenizer(argv[4], c.vocab)
        count = int(argv[5])
        print("prompt,tokens,same_free_running,first_difference,same_next_token,largest_logit_difference")
        for text in PROMPTS:
            prompt = t.encode(text)
            f = llm.generate(llm.FloatModel(c, w), prompt, count)
            i = llm.generate(llm.IntModel(model), prompt, count)
            first = next((k for k in range(count) if f[k] != i[k]), -1)
            fm, im = llm.FloatModel(c, w), llm.IntModel(model)
            same, worst = 0, 0.0
            for k, token in enumerate(prompt + f[:-1]):
                lf, li = fm.step(token), im.step(token)
                if k >= len(prompt) - 1:
                    same += int(np.argmax(lf)) == int(np.argmax(li))
                    worst = max(worst, float(np.abs(lf - li / llm.ONE).max()))
            print('"%s",%d,%d,%d,%d,%.4f' % (text, count, sum(a == b for a, b in zip(f, i)), first, same, worst))
            sys.stderr.write("float:   %s\ninteger: %s\n" % (t.decode(prompt[1:] + f), t.decode(prompt[1:] + i)))
    elif command == "vectors":
        model = open(argv[2], "rb").read()
        t = llm.Tokenizer(argv[3], struct.unpack("<16I", model[:64])[6])
        with open(argv[5], "w") as f:
            for text in PROMPTS:
                prompt = t.encode(text)
                out = llm.generate(llm.IntModel(model), prompt, int(argv[4]))
                f.write("%d;%s;%s\n" % (len(out), " ".join(map(str, prompt)), " ".join(map(str, out))))
    elif command == "tables":
        if argv[2] == "rattle":
            open(argv[3], "w").write(tables_text())
        else:
            assert tables_text() in open(argv[3]).read(), "the tables differ"
            print("the tables agree")


if __name__ == "__main__":
    main(sys.argv)

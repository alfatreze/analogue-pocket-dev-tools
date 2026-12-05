# apdt --set-param-via source: rewrites the default value of a Verilog/SystemVerilog `parameter`
# declaration in the VM copy of the sources. Each argument is SCOPE<TAB>NAME<TAB>VALUE (SCOPE may be
# empty). A spec must match exactly one declaration; nothing is written if any spec fails.
import os, re, sys

SKIP = {'db', 'incremental_db', 'output_files', 'qdb', 'simulation', '.git'}
explicit = [a[len('--file='):] for a in sys.argv[1:] if a.startswith('--file=')]
specs = [a.split('\t') for a in sys.argv[1:] if not a.startswith('--file=')]


def source_files():
    if explicit:
        return explicit
    found = []
    for root, dirs, files in os.walk('.'):
        dirs[:] = [d for d in dirs if d not in SKIP]
        depth = root.count(os.sep)
        if depth > 3:
            dirs[:] = []
        for f in files:
            if f.endswith('.v') or f.endswith('.sv'):
                found.append(os.path.join(root, f)[2:] if root == '.' else os.path.join(root, f)[2:])
    return sorted(found)


def blank_comments(src):
    # Same length, so offsets stay valid; keeps newlines.
    src = re.sub(r'/\*.*?\*/', lambda m: re.sub(r'[^\n]', ' ', m.group(0)), src, flags=re.S)
    return re.sub(r'//[^\n]*', lambda m: ' ' * len(m.group(0)), src)


def module_at(clean, pos):
    last = None
    for m in re.finditer(r'\bmodule\s+\\?([A-Za-z_][\w$]*)', clean):
        if m.start() > pos:
            break
        last = m
    if last is None:
        return None
    end = clean.find('endmodule', last.start())
    if end != -1 and end < pos:
        return None
    return last.group(1)


texts = {}
for f in source_files():
    try:
        with open(f, encoding='utf-8', errors='surrogateescape') as fh:
            texts[f] = fh.read()
    except OSError:
        pass

errors = []
for scope, name, value in specs:
    pat = re.compile(r'(?<![\w$])' + re.escape(name) + r'(\s*=\s*)((?:(?!//)[^,;)\n])*)')
    hits = []
    for f, text in texts.items():
        clean = blank_comments(text)
        for m in pat.finditer(clean):
            start = max(clean.rfind(';', 0, m.start()), clean.rfind('endmodule', 0, m.start()))
            seg = clean[start + 1:m.start()]
            params = [x.end() for x in re.finditer(r'\bparameter\b', seg)]
            locals_ = [x.end() for x in re.finditer(r'\blocalparam\b', seg)]
            if not params or (locals_ and locals_[-1] > params[-1]):
                continue
            if scope and module_at(clean, m.start()) != scope:
                continue
            hits.append((f, m))
    if not hits:
        where = f" in module {scope}" if scope else ''
        errors.append(f"apdt --set-param: no declaration of parameter {name}{where} found in the sources "
                      f"(it may be a localparam, an inlined constant or a port-list default)")
        continue
    if len(hits) > 1:
        locs = ', '.join('%s:%d' % (f, texts[f].count('\n', 0, m.start()) + 1) for f, m in hits[:6])
        errors.append(f"apdt --set-param: parameter {name} is declared {len(hits)} times ({locs}); "
                      f"scope it with MODULE:{name}=...")
        continue
    f, m = hits[0]
    text = texts[f]
    # Offsets come from the comment-blanked copy, so a trailing /* comment */ is left alone.
    old = text[m.start(2):m.start(2) + len(m.group(2).rstrip())]
    texts[f] = text[:m.start(2)] + value + text[m.start(2) + len(old):]
    line = text.count('\n', 0, m.start()) + 1
    print("apdt: set-param %s=%s in %s:%d (was %s)" % (name, value, f, line, old.strip()))

if errors:
    for e in errors:
        print(e, file=sys.stderr)
    sys.exit(1)
for f, text in texts.items():
    with open(f, 'w', encoding='utf-8', errors='surrogateescape') as fh:
        fh.write(text)

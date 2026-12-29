"""shapesum: instruction-shape checks WITHOUT the instructions. A check names a group of code words (spans of the
user's own file at located places); the build hashes those bytes (salted with the tool and group name) and compares
the digest with shapes.txt, made once per known hmi (a group may list one digest per hmi). Nothing in the published
files says which instructions are there: a reader without the hmi learns only that a group of N words hashes to a value.
Groups hold 3 or more words, so a digest cannot be inverted by guessing one instruction at a time.
SHAPES_RECORD=<file>: record mode (append "tool group digest" lines, accept everything; used to make shapes.txt).
"""
import hashlib, os

HERE = os.path.dirname(os.path.abspath(__file__))
_table = None


def _load():
    global _table
    if _table is None:
        _table = {}
        p = os.path.join(HERE, 'shapes.txt')
        if os.path.exists(p):
            for l in open(p):
                w = l.split()
                if len(w) == 3 and not l.startswith('#'): _table.setdefault((w[0], w[1]), set()).add(w[2])
    return _table


def digest(read, tool, group, spans):
    """read(va, nbytes) -> bytes; spans = [(va, nwords), ...] in check order"""
    b = b''.join(read(va, 4 * n) for va, n in spans)
    return hashlib.sha256(b'rcd330-shape\0' + tool.encode() + b'\0' + group.encode() + b'\0' + b).hexdigest()[:24], len(b) // 4


def check(read, tool, group, spans, why=''):
    d, n = digest(read, tool, group, spans)
    assert n >= 3, 'shape group %s/%s: fewer than 3 words (a digest of 1-2 words could be guessed)' % (tool, group)
    rec = os.environ.get('SHAPES_RECORD')
    if rec:
        open(rec, 'a').write('%s %s %s\n' % (tool, group, d))
        return True
    want = _load().get((tool, group))
    assert want is not None, 'shape group %s/%s: not in shapes.txt' % (tool, group)
    assert d in want, 'shape group %s/%s (%s): the code there is not a known shape' % (tool, group, why)
    return True

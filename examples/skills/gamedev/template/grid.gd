extends RefCounted

# A circuit visits each cell exactly once. Bit k connects to the kth direction.
const DIRECTIONS := [Vector2i.UP, Vector2i.RIGHT, Vector2i.DOWN, Vector2i.LEFT]
const TRACKS := [
    [0,1,2,3,7,6,5,4,8,12,13,9,10,14,15,11],
    [0,4,8,12,13,9,5,1,2,6,10,14,15,11,7,3],
    [0,1,5,4,8,12,13,9,10,14,15,11,7,6,2,3]
]
const FINISH := [11,3,3]
var stage := 0
var tiles: Array[int] = []
var undo: Array[int] = []
var powered: Dictionary = {}
var won := false

func start(level: int) -> void:
    stage = level
    tiles.clear()
    undo.clear()
    tiles.resize(16)
    tiles.fill(0)
    var path: Array = TRACKS[level]
    for k in range(1, path.size()):
        var a: int = path[k - 1]
        var b: int = path[k]
        var d := DIRECTIONS.find(Vector2i(b % 4, b >> 2) - Vector2i(a % 4, a >> 2))
        tiles[a] |= 1 << d
        tiles[b] |= 1 << ((d + 2) % 4)
    tiles[0] |= 8
    tiles[FINISH[level]] |= 2
    for i in range(16):
        var turns := (i * 3 + (i >> 2) * 2 + level + 1) % 4
        if level == 0 and i in [0,2,3]:
            turns = 0
        for j in range(turns):
            spin(i)
    connect_power()

func spin(i: int) -> void:
    tiles[i] = ((tiles[i] << 1) & 15) | (tiles[i] >> 3)

func turn(i: int) -> void:
    if won or i < 0 or i >= 16:
        return
    undo.append(i)
    spin(i)
    connect_power()

func back() -> void:
    if undo.is_empty():
        return
    var i: int = undo.pop_back()
    for k in range(3):
        spin(i)
    connect_power()

func connect_power() -> void:
    powered.clear()
    var stack: Array[int] = []
    if tiles[0] & 8:
        stack.append(0)
    while not stack.is_empty():
        var i: int = stack.pop_back()
        if powered.has(i):
            continue
        powered[i] = true
        for d in range(4):
            if tiles[i] & (1 << d):
                var p: Vector2i = Vector2i(i % 4, i >> 2) + DIRECTIONS[d]
                var n := p.y * 4 + p.x
                if Rect2i(0,0,4,4).has_point(p) and (tiles[n] & (1 << ((d + 2) % 4))):
                    stack.append(n)
    won = powered.size() == 16 and (tiles[FINISH[stage]] & 2) != 0

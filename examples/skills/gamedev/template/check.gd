extends SceneTree

var board
var errors := 0

func _initialize() -> void:
    call_deferred("exercise")

func expect(ok: bool, what: String) -> void:
    if not ok:
        errors += 1
        printerr("FAIL: ", what)

func mouse(at: Vector2) -> void:
    var e := InputEventMouseButton.new()
    e.position = at
    e.button_index = MOUSE_BUTTON_LEFT
    e.pressed = true
    board._input(e)

func key(code: Key) -> void:
    var e := InputEventKey.new()
    e.pressed = true
    e.keycode = code
    board._input(e)

func exercise() -> void:
    board = load("res://main.tscn").instantiate()
    root.add_child(board)
    var c = board.circuit
    for level in range(3):
        expect(c.stage == level and not c.won and c.undo.is_empty(), "new stage")
        if level == 0:
            expect(c.powered.keys() == [0,1,2,3,7], "first five nodes light up")
        var snapshot: Array = c.tiles.duplicate()
        mouse(Vector2(50, 50))
        expect(c.undo.is_empty(), "outside click")
        key(KEY_RIGHT)
        key(KEY_SPACE)
        expect(c.undo == [1], "keyboard")
        key(KEY_Z)
        expect(c.undo.is_empty() and c.tiles == snapshot, "undo")
        mouse(board.ORIGIN + Vector2(20, 20))
        expect(c.undo == [0], "mouse")
        key(KEY_R)
        expect(c.tiles == snapshot and c.undo.is_empty(), "reset")
        for i in range(16):
            var turns := (4 - ((i * 3 + (i >> 2) * 2 + level + 1) % 4)) % 4
            if level == 0 and i < 4:
                turns = 0
            var point: Vector2 = board.ORIGIN + Vector2(i%4 + 0.5, (i >> 2) + 0.5) * board.PITCH
            for j in range(turns):
                mouse(point)
        expect(c.won and c.powered.size() == 16, "connect all stations")
        var moves: int = c.undo.size()
        mouse(board.ORIGIN + Vector2(20, 20))
        expect(c.won and c.undo.size() == moves, "lock after win")
        var last: int = c.undo.back()
        key(KEY_Z)
        expect(not c.won, "undo win")
        c.turn(last)
        if level == 1:
            key(KEY_ENTER)
        else:
            mouse(Vector2(100, 635))
    expect(c.stage == 0, "restart after last stage")
    print("POLAR_TEST stages=3 errors=", errors)
    quit(0 if errors == 0 else 1)

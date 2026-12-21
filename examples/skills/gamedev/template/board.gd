extends Node2D

const Grid = preload("res://grid.gd")
const ORIGIN := Vector2(504, 151)
const PITCH := 122
const ICE := Color("78eee4")
const AMBER := Color("ffd596")
const TEXT := Color("e6f4fa")
const DIM := Color("95adbf")
const BACK := Color("0a1220")
const ZONES := ["Арктика", "Полярная ночь", "Белый шум"]
const CMD := [Rect2(68, 614, 155, 54), Rect2(237, 614, 155, 54)]
var circuit := Grid.new()
var focus := 0
var show_focus := false
var time := 0.0

func _ready() -> void:
    circuit.start(0)
    if "--capture" in OS.get_cmdline_user_args():
        capture()

func capture() -> void:
    # Only for a fresh copy. No arbitrary output paths, no overwrite.
    if DisplayServer.get_name() == "headless":
        get_tree().quit(2)
        return
    await RenderingServer.frame_post_draw
    var image := get_viewport().get_texture().get_image()
    var path := "res://preview.png"
    if FileAccess.file_exists(path) or DirAccess.open("res://").is_link("preview.png") or image == null or image.save_png(path) != OK:
        get_tree().quit(2)
        return
    get_tree().quit()

func _process(delta: float) -> void:
    time += delta
    queue_redraw()

func advance() -> void:
    if circuit.won:
        circuit.start((circuit.stage + 1) % Grid.TRACKS.size())
        focus = 0

func click(at: Vector2) -> void:
    if CMD[0].has_point(at):
        if circuit.won:
            advance()
        else:
            circuit.back()
    elif CMD[1].has_point(at):
        circuit.start(circuit.stage)
    else:
        var local := at - ORIGIN
        if not Rect2(0, 0, 4 * PITCH, 4 * PITCH).has_point(local):
            return
        focus = floori(local.y / PITCH) * 4 + floori(local.x / PITCH)
        circuit.turn(focus)

func _input(e: InputEvent) -> void:
    if e is InputEventMouseButton and e.pressed and e.button_index == MOUSE_BUTTON_LEFT:
        show_focus = false
        click(e.position)
    if e is InputEventKey and e.pressed and not e.echo:
        show_focus = true
        match e.keycode:
            KEY_UP: focus = (focus + 12) % 16
            KEY_DOWN: focus = (focus + 4) % 16
            KEY_LEFT: focus = (focus + 15) % 16
            KEY_RIGHT: focus = (focus + 1) % 16
            KEY_Z: circuit.back()
            KEY_R: circuit.start(circuit.stage)
            KEY_ENTER, KEY_SPACE:
                if circuit.won:
                    advance()
                else:
                    circuit.turn(focus)

func label(at: Vector2, value: String, size: int, color: Color) -> void:
    draw_string(ThemeDB.fallback_font, at, value, HORIZONTAL_ALIGNMENT_LEFT, -1, size, color)

func panel(rect: Rect2, fill: Color, rim: Color, radius: int) -> void:
    var box := StyleBoxFlat.new()
    box.bg_color = fill
    box.border_color = rim
    box.set_border_width_all(1)
    box.set_corner_radius_all(radius)
    draw_style_box(box, rect)

func hill(x: float, y: float, w: float, color: Color) -> void:
    var path := PackedVector2Array()
    for v in [Vector2(-1, 0.32), Vector2(-0.19,-0.46), Vector2(0.08,-0.55), Vector2(1,0.32)]:
        path.append(Vector2(x,y) + w * v)
    draw_colored_polygon(path, color)

func landscape() -> void:
    for i in range(120):
        var x := 74 + (i * 181) % 317
        var y := 288 + (i * 337) % 126
        draw_circle(Vector2(x,y), 0.7 + 0.45 * sin(time + i), DIM)
    var moon := Vector2(287,352)
    for k in range(6,0,-1):
        draw_circle(moon, 44 + 6 * k, Color(ICE,0.025))
    draw_circle(moon, 45, ICE if circuit.won else AMBER, true, -1, true)
    hill(279,417,109,Color("284863"))
    hill(151,426,80,Color("3c6179"))
    hill(237,424,95,Color("142b40"))
    draw_rect(Rect2(67,451,330,20),BACK)
    draw_line(Vector2(68,451),Vector2(392,451),Color("36546d"))
    var tower := Vector2(155,337)
    draw_line(tower,Vector2(155,380),TEXT,3)
    draw_circle(tower,4,AMBER)
    for k in range(1,4):
        draw_arc(tower, k * 10 + sin(time*2)*2, -2.45, -0.69, 20, Color(AMBER,0.7 - 0.14*k),2,true)

func tile(i: int) -> void:
    var mid := ORIGIN + Vector2(i%4 + 0.5, (i >> 2) + 0.5) * PITCH
    var rect := Rect2(mid - Vector2(58,58), Vector2(116,116))
    var live := circuit.powered.has(i)
    var edge := Color("436974") if live else Color("27394e")
    var hover := rect.has_point(get_local_mouse_position()) or (show_focus and focus == i)
    panel(rect, Color("15363e") if live else Color("132237"), TEXT if hover else edge, 16)
    var color := ICE if live else Color("577188")
    for d in range(4):
        if circuit.tiles[i] & (1 << d):
            var end := mid + Vector2(Grid.DIRECTIONS[d]) * (PITCH / 2.0)
            draw_line(mid,end,Color(color,0.13),21,true)
            draw_line(mid,end,color,8,true)
    draw_circle(mid,17,color,true,-1,true)
    draw_circle(mid,13,BACK,true,-1,true)
    draw_circle(mid,7 if live else 4,color,true,-1,true)

func _draw() -> void:
    draw_rect(Rect2(0,0,1120,760),BACK)
    draw_circle(Vector2(82,64),12,ICE,true,-1,true)
    draw_circle(Vector2(82,64),6,BACK,true,-1,true)
    label(Vector2(112,71), "ПОЛЯРНАЯ СВЯЗЬ", 19, TEXT)
    label(Vector2(851,71), "СТАНЦИЯ    0%d  /  03" % (circuit.stage + 1), 17, DIM)
    draw_line(Vector2(68,101),Vector2(1052,101),Color("293d55"))
    label(Vector2(68,183), "На связи!" if circuit.won else ZONES[circuit.stage], 41, TEXT)
    label(Vector2(68,231), "Поворачивайте секции, чтобы", 20, DIM)
    label(Vector2(68,260), "соединить все узлы с маяком.", 20, DIM)
    landscape()
    label(Vector2(68,499),"УЗЛЫ",15,DIM)
    label(Vector2(255,499),"ХОДЫ",15,DIM)
    label(Vector2(68,546),"%02d / 16" % circuit.powered.size(),33,ICE)
    label(Vector2(255,546),"%02d" % circuit.undo.size(),33,TEXT)
    for i in range(16):
        draw_rect(Rect2(68+i*20.3,569,16,5),ICE if i < circuit.powered.size() else Color("253952"))
    panel(CMD[0],ICE if circuit.won else Color("20364a"),Color("36546d"),12)
    panel(CMD[1],BACK,Color("36546d"),12)
    var next := "Сначала" if circuit.stage == 2 else "Дальше"
    label(Vector2(101,648),next if circuit.won else "Отмена",19,BACK if circuit.won else TEXT)
    label(Vector2(272,648),"Заново",19,TEXT)
    for i in range(16):
        tile(i)
    for k in range(2):
        var x := ORIGIN.x + (4 * PITCH if k else 0)
        var y: float = ORIGIN.y + (0.5 + ((Grid.FINISH[circuit.stage] >> 2) if k else 0)) * PITCH
        var tip := Vector2(x + (28 if k else -28),y)
        var color := AMBER if k and not circuit.won else ICE
        draw_line(Vector2(x,y),tip,color,6)
        draw_circle(tip,11,color,true,-1,true)
        draw_circle(tip,6,BACK,true,-1,true)
    label(Vector2(512,708),"Щелчок или пробел — поворот     Z — отмена     R — заново",16,DIM)

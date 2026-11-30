# Draft boxes measured on 1500x2000 / 2000x1500 previews; scaled x2.04 to full resolution.
S = 3060 / 1500
def b(x0, y0, x1, y1):
    return [round(x0*S), round(y0*S), round((x1-x0)*S), round((y1-y0)*S)]
CASES = [
 ("pump-87", "real_gas_pump.webp", "87", b(590,1350,674,1449), "hard", ["photo", "physical-button", "distractor:87 octane label"]),
 ("pump-93", "real_gas_pump.webp", "93", b(776,1353,862,1449), "hard", ["photo", "physical-button"]),
 ("pump-insert-card", "real_gas_pump.webp", "INSERT membership card", b(755,788,858,862), "hard", ["photo-of-screen", "glare"]),
 ("pump-scan", "real_gas_pump.webp", "SCAN digital membership on the app", b(608,788,672,840), "hard", ["photo-of-screen", "small-text"]),
 ("pump-key-5", "real_gas_pump.webp", "5", b(700,1045,727,1070), "hard", ["photo", "keypad", "tiny", "distractor:digits on display"]),
 ("vapor-maint-switch", "real_vapor_control_panel.webp", "Maint. Switch", b(193,570,457,888), "hard", ["photo", "rotary-switch", "label-below-control"]),
 ("vapor-power-switch", "real_vapor_control_panel.webp", "Power Switch", b(988,476,1342,918), "hard", ["photo", "rotary-switch", "label-below-control"]),
 ("vapor-f1", "real_vapor_control_panel.webp", "F1", b(569,1505,639,1558), "medium", ["photo", "physical-button"]),
 ("vapor-f4", "real_vapor_control_panel.webp", "F4", b(829,1495,899,1548), "medium", ["photo", "physical-button"]),
 ("vapor-esc", "real_vapor_control_panel.webp", "ESC", b(915,1492,985,1545), "medium", ["photo", "physical-button"]),
 ("vapor-maintenance", "real_vapor_control_panel.webp", "Maintenance", b(606,1388,770,1434), "hard", ["photo-of-screen", "low-contrast"]),
 ("vapor-faults", "real_vapor_control_panel.webp", "Faults & Alarms", b(773,1383,942,1430), "hard", ["photo-of-screen", "low-contrast"]),
 ("ais-reset", "real_additive_injection_panel.webp", "Reset", b(400,525,516,680), "medium", ["photo", "physical-button", "label-below-control"]),
 ("ais-stop", "real_additive_injection_panel.webp", "Stop", b(876,508,974,670), "hard", ["photo", "physical-button", "label-below-control", "distractor:STOP warning sign", "partly-covered-by-note"]),
 ("phone-off", "real_cordless_phone.webp", "OFF", b(655,1330,740,1402), "medium", ["photo", "physical-button"]),
 ("phone-menu", "real_cordless_phone.webp", "Menu", b(655,1205,742,1265), "medium", ["photo", "physical-button"]),
 ("phone-redial", "real_cordless_phone.webp", "Redial", b(424,1198,512,1252), "medium", ["photo", "physical-button"]),
 ("phone-voice", "real_cordless_phone.webp", "Voice", b(658,1275,740,1320), "medium", ["photo", "physical-button"]),
 ("phone-key-5", "real_cordless_phone.webp", "5", b(520,1493,626,1567), "hard", ["photo", "keypad", "distractor:digits on label and display"]),
 ("phone-play-stop", "real_cordless_phone.webp", "Play/Stop", b(1270,1460,1367,1507), "hard", ["photo", "physical-button", "small-text"]),
 ("phone-delete", "real_cordless_phone.webp", "Delete", b(1266,1606,1352,1652), "hard", ["photo", "physical-button", "distractor:MUTE DELETE key"]),
 ("tank-home", "real_tank_monitor.webp", "Home", b(1060,523,1112,582), "medium", ["photo-of-screen", "icon-with-label"]),
 ("tank-favorites", "real_tank_monitor.webp", "Favorites", b(1060,593,1122,650), "medium", ["photo-of-screen", "icon-with-label"]),
 ("tank-menu", "real_tank_monitor.webp", "Menu", b(1066,653,1120,710), "medium", ["photo-of-screen", "icon-with-label"]),
 ("tank-actions", "real_tank_monitor.webp", "Actions", b(1068,716,1124,772), "medium", ["photo-of-screen", "icon-with-label"]),
 ("tank-overview-tab", "real_tank_monitor.webp", "Tank Overview", b(1206,515,1324,542), "hard", ["photo-of-screen", "tab", "small-text", "distractor:Overview tab"]),
 ("tank-share", "real_tank_monitor.webp", "Share", b(1653,498,1747,527), "hard", ["photo-of-screen", "small-text"]),
]

# Release schema probe comparison

- Old schema: 10595 tokens (42380 bytes), 33 tools
- New schema: 8601 tokens (34402 bytes), 33 tools
- Delta: -1994 tokens

| Tool | Old | New | Delta |
|---|---:|---:|---:|
| ask_user_question | 386 | 280 | -106 |
| browser_click | 151 | 131 | -20 |
| browser_navigate | 226 | 205 | -21 |
| browser_read | 157 | 137 | -20 |
| browser_snapshot | 167 | 147 | -20 |
| browser_type | 213 | 194 | -19 |
| deploy_skill | 378 | 204 | -174 |
| enter_plan_mode | 181 | 160 | -21 |
| exit_plan_mode | 189 | 169 | -20 |
| get_command_or_subagent_output | 351 | 255 | -96 |
| grep | 526 | 366 | -160 |
| image_edit | 433 | 414 | -19 |
| image_gen | 254 | 235 | -19 |
| kill_command_or_subagent | 180 | 160 | -20 |
| list_dir | 192 | 173 | -19 |
| monitor | 353 | 229 | -124 |
| qidi_build_ImageToVideo | 414 | 394 | -20 |
| qidi_build_SchedulerCreate | 311 | 290 | -21 |
| qidi_build_UpdateGoal | 273 | 253 | -20 |
| read_file | 400 | 268 | -132 |
| reference_to_video | 512 | 491 | -21 |
| run_terminal_command | 729 | 481 | -248 |
| scheduler_delete | 111 | 90 | -21 |
| scheduler_list | 76 | 56 | -20 |
| search_replace | 304 | 231 | -73 |
| search_tool | 196 | 143 | -53 |
| skill | 269 | 237 | -32 |
| spawn_subagent | 1462 | 1257 | -205 |
| think | 256 | 152 | -104 |
| todo_write | 304 | 284 | -20 |
| use_tool | 220 | 142 | -78 |
| wait_commands_or_subagents | 278 | 258 | -20 |
| write | 147 | 118 | -29 |

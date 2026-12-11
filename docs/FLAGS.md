> 开关登记表（PIPE-FLAG-007）：每个开关一行，六列固定，列名不得改写。
> `status` 只取 `active`（在用）、`graduated`（已转正）、`removed`（已删除）。
> 到期前 7 天由周度巡检开 `type/chore` issue 提醒 owner；到期当天仍为 `active` 判不符合（PIPE-FLAG-008）。

| flag | owner | issue | due | default | status |
|---|---|---|---|---|---|
| `icon_size` | `VerNe` | `#14` | `2027-02-09` | `Small (16)` | `active` |
| `--hotkey-probe` | `VerNe` | `#30` | `2027-03-11` | `off` | `active` |

> 行为说明（issue #22）：`icon_size` 选档后**即时生效**——主面板、Draw 左轨按钮与画布可用宽、托盘图标当帧跟随，无需重启；档位仍持久化到 fsc.db，下次启动回填。默认 `Small (16)` 与基线观感等价。

# 路线图

只放接下来一两个版本。未排期的需求在 [backlog](backlog.md)；有设计的条目链接到 [proposals/](proposals/)。

## 下一版

- **Hash 字段 TTL**——能力 `hashFieldTtl`（`Argument { HPERSIST, since: Redis 7.4 / Valkey 9.0 }`，未知时禁用）
  与 `hashSetEx` 已随 Hash 保存登记，界面按 `hashFieldTtl.usable` 开放，见 [backend/capabilities](backend/capabilities.md)
  「Hash 保存」与 backlog「Redis 8 新类型与能力」。

## 再下一版

- **Bitmap 模式**——STRING 的显式查看模式，不是第七种类型。见 backlog「Bitmap」。
- **Redis 8 新类型从 JSON 开始**。见 backlog「Redis 8 新类型与能力」。

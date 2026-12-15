<div align="center">

<a id="top"></a>

# 🧱 Mem Materia

### Примитивы памяти Rust с явным владением

[![crates.io](https://img.shields.io/crates/v/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![docs.rs](https://img.shields.io/docsrs/mem-materia?cacheSeconds=86400)](https://docs.rs/mem-materia)
[![Downloads](https://img.shields.io/crates/d/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![CI](https://github.com/F000NKKK/mem-materia/actions/workflows/ci.yml/badge.svg)](https://github.com/F000NKKK/mem-materia/actions/workflows/ci.yml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-orange.svg)](Cargo.toml)

🇺🇸 [English](README.md) | 🇷🇺 **Русский**

[Архитектура](ARCHITECTURE.ru.md) • [Исходники](crates/) • [Разработка](#-разработка)

</div>

---

## 📖 Обзор

Библиотека управления владением памятью для Rust, независимая от сетевого
стека и асинхронного исполнения. Перенос владельца и выделение диапазонов
не копируют полезную нагрузку. Разделяемое владение используется только
при необходимости. Платформенные реализации подключаются явно.

На первом этапе реализованы переносимые диапазоны, составные буферы,
курсор и выровненное хранилище на глобальном аллокаторе.


| Крейт | Назначение |
|---|---|
| `mem-materia-core` | Диапазоны, владение, цепочки буферов и курсоры |
| `mem-materia-platform` | Контракт выровненного инициализированного хранилища |
| `mem-materia-backend-native` | Выровненная память, ограниченные slab-пулы и опциональный CPU dispatch |
| `mem-materia` | Фасад, нативная куча подключается явно |

## 🎓 Пример

```rust
use mem_materia::{BufferChain, Segment};

let mut input = BufferChain::new(1024, 8);
input.push(Segment::new(b"firstsecond".to_vec())).unwrap();
let first = input.take_prefix(5).unwrap();
assert_eq!(first.chunks().next(), Some(b"first".as_slice()));
assert_eq!(input.chunks().next(), Some(b"second".as_slice()));
```

Используйте `input.discard_prefix(n)`, если обработанные байты больше не нужны.
В отличие от `take_prefix`, операция не создаёт второго владельца при
частичном удалении сегмента.

## 🧩 Архитектура

Переносимое ядро использует `no_std + alloc`. Первый сегмент хранится внутри цепочки, дополнительные метаданные выделяются только для нескольких сегментов. При разделении внутри одного блока создаётся разделяемый владелец, без копирования содержимого. Нативный backend содержит ограниченный `SlabPool`, владеющие и заимствованные lease, пакетное и групповое резервирование. Исчерпание возвращает ошибку, без дополнительной аллокации. Feature `runtime-dispatch` выбирает доступное ядро битовой карты при создании пула. Отображения страниц ОС и интеграция с последующими I/O-провайдерами остаются отдельными этапами.

Feature `aligned-pool` отдельно открывает `AlignedPool` с ленивым выделением отдельных блоков, лимитом слотов, явным освобождением свободных блоков и `Ok(None)` при исчерпании. Для него требуется `std`. Оба пула сохраняют исходного владельца; автоматического переключения между ними нет.

## 🛠️ Разработка

```sh
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
cargo check --workspace
cargo test --workspace
```

Матрица поддерживаемых фич описана в архитектуре и CI репозитория.

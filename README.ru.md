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

[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](Cargo.toml)

🇺🇸 [English](README.md) | 🇷🇺 **Русский**

[Установка](#-установка) • [История изменений](CHANGELOG.md) • [Архитектура](ARCHITECTURE.ru.md) • [Исходники](crates/) • [Разработка](#-разработка)

</div>

---

## 📖 Обзор

Библиотека управления владением памятью для Rust, независимая от сетевого
стека и асинхронного исполнения. Перенос владельца и выделение диапазонов
не копируют полезную нагрузку. Разделяемое владение используется только
при необходимости. Платформенные реализации подключаются явно.

На первом этапе реализованы переносимые диапазоны, составные буферы,
курсор и выровненное хранилище на глобальном аллокаторе.
`BufferChain::try_push` возвращает типизированные ошибки лимитов и выделения
дескрипторов, сохраняя исходный сегмент.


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

Фича `sharded-pool` отдельно включает
`native::ShardedGenerationalPool<T>` для типизированных слотов с доступом
из нескольких потоков. Она использует `std`, но не включает `aligned-pool`.
Методы `with` и `with_mut` дают ограниченное временем callback заимствование
для чтения и изменения; `try_with` и `try_with_mut` возвращают признак
занятости шарда без ожидания. Заимствование не может пережить блокировку,
а callback не должен повторно вызывать блокирующие операции пула.
Для одного владельца есть переносимый `GenerationalSlab<T>` без фич.

### Атомарный пул типизированных значений

С фичей `native` на целях с 64-битными атомиками доступен `AtomicTypedPool<T>`.
Он выдаёт разделяемые заимствования и допускает изменение через короткий
callback. Занятый слот возвращает `SlotBusy`; это не устаревший ключ.
Для совместного доступа из потоков нужен `T: Send + Sync`.

```rust
use mem_materia::native::{AtomicTypedPool, SlotBusy};

let pool = AtomicTypedPool::try_new(1).unwrap();
let key = pool.try_insert_from(0, String::from("job")).unwrap();
let lease = pool.try_read(key).unwrap().unwrap();
assert_eq!(lease.as_str(), "job");
assert_eq!(pool.try_remove(key), Err(SlotBusy));
drop(lease);
assert_eq!(pool.try_with_mut(key, |job| job.push('!')), Ok(Some(())));
assert_eq!(pool.try_remove(key).unwrap().as_deref(), Some("job!"));
```

## Аппаратные возможности

Платформенный крейт использует [Cap Potentia 0.1.0](https://crates.io/crates/cap-potentia) для типизированных наборов возможностей CPU и контрактов провайдеров. Ядро остаётся без зависимостей. Обнаружение CPU кешируется, выбор вычислительного ядра выполняется при создании пула. Linux, Windows и macOS используют единые переносимые контракты.

## 📦 Установка

Линия `0.5.0` требует Rust **1.100.0** или новее и использует редакцию
Rust 2024 (Cargo resolver 3). Все четыре крейта имеют общую версию и MSRV.
Для линии 0.1 минимальной версией остаётся Rust 1.85.
Статус релиза и изменения — в [CHANGELOG.md](CHANGELOG.md).

```toml
[dependencies]
mem-materia = "0.5.0"
# Для slab-пула:
# mem-materia = { version = "0.5.0", features = ["native"] }
# Для CPU dispatch и ленивого пула:
# mem-materia = { version = "0.5.0", features = ["runtime-dispatch", "aligned-pool"] }
```

| Крейт | Реестр | Документация |
| --- | --- | --- |
| [mem-materia-core](crates/mem-materia-core/README.md) | [crates.io](https://crates.io/crates/mem-materia-core) | [docs.rs](https://docs.rs/mem-materia-core) |
| [mem-materia-platform](crates/mem-materia-platform/README.md) | [crates.io](https://crates.io/crates/mem-materia-platform) | [docs.rs](https://docs.rs/mem-materia-platform) |
| [mem-materia-backend-native](crates/mem-materia-backend-native/README.md) | [crates.io](https://crates.io/crates/mem-materia-backend-native) | [docs.rs](https://docs.rs/mem-materia-backend-native) |
| [mem-materia](crates/mem-materia/README.md) | [crates.io](https://crates.io/crates/mem-materia) | [docs.rs](https://docs.rs/mem-materia) |

## 🧩 Архитектура

Переносимое ядро использует `no_std + alloc`. Первый сегмент хранится внутри цепочки, дополнительные метаданные выделяются только для нескольких сегментов. При разделении внутри одного блока создаётся разделяемый владелец, без копирования содержимого. Нативный backend содержит ограниченный `SlabPool`, владеющие и заимствованные lease, пакетное и групповое резервирование. Исчерпание возвращает ошибку, без дополнительной аллокации. Feature `runtime-dispatch` выбирает доступное ядро битовой карты при создании пула. Отображения страниц ОС и интеграция с последующими I/O-провайдерами остаются отдельными этапами.

Feature `aligned-pool` отдельно открывает `AlignedPool` с ленивым выделением отдельных блоков, лимитом слотов, явным освобождением свободных блоков и `Ok(None)` при исчерпании. Для него требуется `std`. Метод `AlignedPool::try_new` возвращает типизированный `PoolError` при ошибке создания. Оба пула сохраняют исходного владельца; автоматического переключения между ними нет.

Следующий релиз добавляет переносимые типизированные хранилища: `Slab`
с переиспользуемыми индексами, `GenerationalSlab` с проверяемыми ключами
`GenerationKey` и `GenerationalPool` фиксированной ёмкости. Старый ключ не
даёт доступа к новому значению. Эти типы не заменяют нативный `SlabPool`
для выровненных байтовых буферов.

## 🛠️ Разработка

```sh
rustup toolchain install 1.100.0
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
cargo check --workspace
cargo +1.100.0 test --workspace --all-features
```

Матрица поддерживаемых фич описана в архитектуре и CI репозитория.

### Выпуск воркспейса

Метаданные и журнал изменений 0.5.0 готовы. После CI публикуйте без повторного бампа: `python3 scripts/release.py --publish`.
Перед бампом запиши изменения в раздел `## [Unreleased]` файла `CHANGELOG.md`.
Без `--publish` файлы готовятся локально для проверки. С `--publish` нужны
доступ к реестру Cargo и авторизованный `gh`: скрипт проверяет сборку,
коммитит бамп, публикует пакеты в порядке зависимостей и сверяет архивы
перед созданием одного тега и GitHub-релиза. После сбоя запусти на том же
коммите `python3 scripts/release.py --publish`.
Если номер версии уже поднят вручную, `--finalize` датирует запись этой версии
без повторного бампа.

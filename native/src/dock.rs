//! 应用栏的排列：应用的先后，以及哪些应用放在一个组里。

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Item {
    App(String),
    Group(Group),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub open: bool,
    pub apps: Vec<String>,
}

/// 拖到哪里。里面是目标应用或组的 id
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Before(String),
    After(String),
    /// 放进组里；目标是应用时，两个应用组成新的组
    Into(String),
    End,
}

impl Item {
    fn is(&self, id: &str) -> bool {
        match self {
            Self::App(app) => app == id,
            Self::Group(group) => group.id == id,
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.is(id) || matches!(self, Self::Group(group) if group.apps.iter().any(|app| app == id))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Dock {
    items: Vec<Item>,
}

impl Dock {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// 和应用列表对齐：去掉没有的，补上新的
    pub fn sync<'a>(&mut self, apps: impl Iterator<Item = &'a str> + Clone) {
        let exists = |id: &String| apps.clone().any(|app| app == id);
        self.items.retain_mut(|item| match item {
            Item::App(id) => exists(id),
            Item::Group(group) => {
                group.apps.retain(exists);
                !group.apps.is_empty()
            }
        });
        for id in apps.clone() {
            if !self.items.iter().any(|item| item.contains(id)) {
                self.items.push(Item::App(id.into()));
            }
        }
    }

    pub fn first_app(&self) -> Option<&str> {
        match self.items.first()? {
            Item::App(id) => Some(id),
            Item::Group(group) => group.apps.first().map(String::as_str),
        }
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.items.iter().find_map(|item| match item {
            Item::Group(group) if group.id == id => Some(group),
            _ => None,
        })
    }

    pub fn group_mut(&mut self, id: &str) -> Option<&mut Group> {
        self.items.iter_mut().find_map(|item| match item {
            Item::Group(group) if group.id == id => Some(group),
            _ => None,
        })
    }

    /// 应用在不在某个组里
    pub fn is_grouped(&self, app: &str) -> bool {
        self.items.iter().any(|item| item.contains(app) && !item.is(app))
    }

    /// 解散组，里面的应用留在原来的位置
    pub fn dissolve(&mut self, id: &str) {
        let Some(index) = self.items.iter().position(|item| item.is(id)) else { return };
        if let Item::Group(group) = self.items.remove(index) {
            self.items.splice(index..index, group.apps.into_iter().map(Item::App));
        }
    }

    /// 移动应用或组。新建了组时返回它的 id
    pub fn place(&mut self, id: &str, place: &Place, name: impl FnOnce() -> String) -> Option<String> {
        let from = self.items.iter().position(|item| item.contains(id))?;
        let target = match place {
            Place::Before(target) | Place::After(target) | Place::Into(target) => {
                // 放到自己身上，或者把组放进它自己里面，都不用动
                if target == id || (self.items[from].is(id) && self.items[from].contains(target)) {
                    return None;
                }
                self.items.iter().any(|item| item.contains(target)).then_some(target)?;
                Some(target)
            }
            Place::End => None,
        };
        let moved = if self.items[from].is(id) {
            self.items.remove(from)
        } else if let Item::Group(group) = &mut self.items[from] {
            group.apps.retain(|app| app != id);
            Item::App(id.into())
        } else {
            return None;
        };
        let created = self.insert(moved, target.map(String::as_str), place, name);
        self.items.retain(|item| !matches!(item, Item::Group(group) if group.apps.is_empty()));
        created
    }

    fn insert(&mut self, moved: Item, target: Option<&str>, place: &Place, name: impl FnOnce() -> String) -> Option<String> {
        let found = target.and_then(|target| Some((target, self.items.iter().position(|item| item.contains(target))?)));
        let Some((target, index)) = found else {
            self.items.push(moved);
            return None;
        };
        let after = !matches!(place, Place::Before(_));
        let into = matches!(place, Place::Into(_));
        match (&mut self.items[index], moved) {
            (Item::Group(group), Item::App(app)) if group.id == target && into => group.apps.push(app),
            (Item::Group(group), Item::App(app)) if group.id != target => {
                let at = group.apps.iter().position(|item| item == target).unwrap_or_default();
                group.apps.insert(at + after as usize, app);
            }
            (slot @ Item::App(_), Item::App(app)) if into => {
                let id = uuid::Uuid::new_v4().to_string();
                *slot = Item::Group(Group { id: id.clone(), name: name(), open: true, apps: vec![target.into(), app] });
                return Some(id);
            }
            (_, moved) => self.items.insert(index + after as usize, moved),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock(apps: &str) -> Dock {
        let mut dock = Dock::default();
        dock.sync(apps.split(' '));
        dock
    }

    /// 写成 “a [b c] d”
    fn shape(dock: &Dock) -> String {
        let item = |item: &Item| match item {
            Item::App(id) => id.clone(),
            Item::Group(group) => format!("[{}]", group.apps.join(" ")),
        };
        dock.items.iter().map(item).collect::<Vec<_>>().join(" ")
    }

    fn put(dock: &mut Dock, id: &str, place: Place) -> Option<String> {
        dock.place(id, &place, || "组".into())
    }

    #[test]
    fn apps_can_be_reordered() {
        let mut dock = dock("a b c");
        put(&mut dock, "c", Place::Before("a".into()));
        assert_eq!(shape(&dock), "c a b");
        put(&mut dock, "c", Place::After("a".into()));
        assert_eq!(shape(&dock), "a c b");
        put(&mut dock, "a", Place::End);
        assert_eq!(shape(&dock), "c b a");
        put(&mut dock, "a", Place::Into("a".into()));
        assert_eq!(shape(&dock), "c b a");
    }

    #[test]
    fn an_app_dropped_on_another_makes_a_group() {
        let mut dock = dock("a b c d");
        let group = put(&mut dock, "c", Place::Into("a".into())).unwrap();
        assert_eq!(shape(&dock), "[a c] b d");
        assert_eq!(put(&mut dock, "b", Place::Into(group.clone())), None);
        put(&mut dock, "d", Place::Before("c".into()));
        assert_eq!(shape(&dock), "[a d c b]");
        // 组里不再套组
        put(&mut dock, "b", Place::Into("a".into()));
        assert_eq!(shape(&dock), "[a b d c]");
        put(&mut dock, "d", Place::Before(group.clone()));
        assert_eq!(shape(&dock), "d [a b c]");
        dock.dissolve(&group);
        assert_eq!(shape(&dock), "d a b c");
    }

    #[test]
    fn groups_move_as_a_whole() {
        let mut dock = dock("a b c d");
        let first = put(&mut dock, "b", Place::Into("a".into())).unwrap();
        let second = put(&mut dock, "d", Place::Into("c".into())).unwrap();
        put(&mut dock, &first, Place::After("d".into()));
        assert_eq!(shape(&dock), "[c d] [a b]");
        put(&mut dock, &first, Place::Into(second.clone()));
        assert_eq!(shape(&dock), "[c d] [a b]");
        put(&mut dock, &first, Place::Before("a".into()));
        assert_eq!(shape(&dock), "[c d] [a b]");
        put(&mut dock, &second, Place::End);
        assert_eq!(shape(&dock), "[a b] [c d]");
    }

    #[test]
    fn an_empty_group_goes_away() {
        let mut dock = dock("a b c");
        let group = put(&mut dock, "b", Place::Into("a".into())).unwrap();
        put(&mut dock, "a", Place::End);
        assert_eq!(shape(&dock), "[b] c a");
        put(&mut dock, "b", Place::Before(group));
        assert_eq!(shape(&dock), "b c a");
    }

    #[test]
    fn follows_the_list_of_apps() {
        let mut dock = dock("a b c");
        put(&mut dock, "b", Place::Into("a".into()));
        dock.sync("b c new".split(' '));
        assert_eq!(shape(&dock), "[b] c new");
        let saved = serde_json::to_string(&dock).unwrap();
        assert_eq!(serde_json::from_str::<Dock>(&saved).unwrap(), dock);
    }
}

use crate::ObjectId;

/// Why a game, scene or edit was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GameError {
    #[error("no object {0:?} in the scene")]
    NoObject(ObjectId),
    #[error("object {0:?} is already in the scene")]
    DuplicateId(ObjectId),
    #[error("making {child:?} a child of {parent:?} would make a loop")]
    ParentLoop { child: ObjectId, parent: ObjectId },
    #[error("the scene holds more than {max} objects")]
    TooManyObjects { max: usize },
    #[error("object {0:?} carries more than {1} components")]
    TooManyComponents(ObjectId, usize),
    #[error("the parent chain of {0:?} is deeper than {1}")]
    TooDeep(ObjectId, usize),
    #[error("no scene named {0:?}")]
    NoScene(String),
    #[error("no prefab named {0:?}")]
    NoPrefab(String),
    #[error("{field} is not a finite number")]
    NotFinite { field: &'static str },
    #[error("{0}")]
    Invalid(String),
    #[error("the file is not a SolidCraft game: {0}")]
    Format(String),
}

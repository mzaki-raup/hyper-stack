//! The picture a transform or an action wears on the canvas (§4.3.3): a
//! glyph for what it does, in the colour of its class. Hop ships about 250
//! transform types and keeps adding; a type with no row here is drawn with
//! the generic picture and named, never dropped.

use egui::Color32;
use hs_ui::icons::ph;

use crate::hopfile::Kind;

/// What a node does, broadly: one colour each from the shared palette of
/// eight (`hs_ui::palette8`), so the classes read apart on either theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Input,
    Output,
    Transform,
    Flow,
    Script,
    Lookup,
    Utility,
    External,
}

impl Class {
    pub fn colour(self) -> Color32 {
        hs_ui::palette8::by_index(match self {
            Class::Input => 0,
            Class::Output => 1,
            Class::Transform => 2,
            Class::Flow => 3,
            Class::Script => 4,
            Class::Lookup => 5,
            Class::Utility => 6,
            Class::External => 7,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Picture {
    pub glyph: &'static str,
    /// `None` for a type with no picture of its own: the generic one.
    pub class: Option<Class>,
}

impl Picture {
    /// The class's colour; the generic picture takes `kind`, the colour of
    /// the file kind it is in.
    pub fn colour(self, kind: Color32) -> Color32 {
        self.class.map_or(kind, Class::colour)
    }
}

/// The picture of the Hop type `type_id` in a file of `kind`.
pub(crate) fn of(kind: Kind, type_id: &str) -> Picture {
    let known = match kind {
        Kind::Pipeline => transform(type_id),
        Kind::Workflow => action(type_id),
    };
    match known {
        Some((glyph, class)) => Picture {
            glyph,
            class: Some(class),
        },
        None => Picture {
            glyph: match kind {
                Kind::Pipeline => ph::CUBE,
                Kind::Workflow => ph::PUZZLE_PIECE,
            },
            class: None,
        },
    }
}

/// A transform's picture: the types by name, then the families Hop names
/// by a prefix (a product) or a suffix (what it does to rows).
fn transform(id: &str) -> Option<(&'static str, Class)> {
    use Class::*;
    Some(match id {
        // Input
        "DataGrid" => (ph::TABLE, Input),
        "RowGenerator" => (ph::ROWS, Input),
        "TableInput" => (ph::DATABASE, Input),
        "CSVInput" => (ph::FILE_CSV, Input),
        "TextFileInput" | "TextFileInput2" | "PropertyInput" | "YamlInput" => {
            (ph::FILE_TEXT, Input)
        }
        "JsonInput" | "JsonNormalizeInput" => (ph::BRACKETS_CURLY, Input),
        "ExcelInput" => (ph::FILE_XLS, Input),
        "getXMLData" | "XMLInputStream" => (ph::FILE_CODE, Input),
        "GetFileNames" | "GetSubFolders" | "GetFilesRowsCount" => (ph::FOLDER_OPEN, Input),
        "LoadFileInput" => (ph::FILE_ARROW_DOWN, Input),
        "GetVariable" => (ph::SLIDERS_HORIZONTAL, Input),
        "SystemInfo" | "GetLoggingInfo" => (ph::GAUGE, Input),
        "RandomValue" => (ph::DICE_FIVE, Input),
        "Sequence" => (ph::LIST_NUMBERS, Input),
        "RowsFromResult" | "FilesFromResult" => (ph::TRAY_ARROW_DOWN, Input),
        // Output
        "TableOutput" | "InsertUpdate" | "Update" | "SynchronizeAfterMerge" => {
            (ph::FLOPPY_DISK, Output)
        }
        "Delete" => (ph::TRASH, Output),
        "TextFileOutput"
        | "PropertyOutput"
        | "JsonOutput"
        | "EnhancedJsonOutput"
        | "AdvancedXMLOutput"
        | "XMLOutput"
        | "TypeExitExcelWriterTransform" => (ph::FILE_ARROW_UP, Output),
        "RowsToResult" | "FilesToResult" => (ph::TRAY_ARROW_UP, Output),
        "SetVariable" => (ph::SLIDERS, Output),
        // Transform
        "SelectValues" => (ph::COLUMNS, Transform),
        "Constant" | "SetValueConstant" | "SetValueField" | "CheckSum" => (ph::HASH, Transform),
        "Calculator" => (ph::CALCULATOR, Transform),
        "Formula" | "OpenFormula" => (ph::FUNCTION, Transform),
        "SortRows" => (ph::SORT_ASCENDING, Transform),
        "ReplaceString" | "StringOperations" | "StringCut" => (ph::TEXT_AA, Transform),
        "ValueMapper" => (ph::SWAP, Transform),
        "SplitFieldToRows3" | "FieldSplitter" | "Normaliser" => (ph::ARROWS_SPLIT, Transform),
        "ConcatFields" | "Denormaliser" | "Flattener" => (ph::ARROWS_MERGE, Transform),
        "Unique" | "UniqueRowsByHashSet" => (ph::FINGERPRINT, Transform),
        "GroupBy" | "MemoryGroupBy" | "AnalyticQuery" => (ph::SIGMA, Transform),
        "CloneRow" => (ph::COPY, Transform),
        "NumberRange" => (ph::LIST_NUMBERS, Transform),
        "IfNull" | "NullIf" => (ph::EQUALS, Transform),
        "SampleRows" | "ReservoirSampling" => (ph::FUNNEL_SIMPLE, Transform),
        "AddXML" => (ph::FILE_CODE, Transform),
        // Flow
        "FilterRows" | "JavaFilter" => (ph::FUNNEL, Flow),
        "SwitchCase" => (ph::ARROWS_SPLIT, Flow),
        "Dummy" => (ph::CIRCLE, Flow),
        "Abort" => (ph::HAND_PALM, Flow),
        "BlockingTransform" | "BlockUntilTransformsFinish" => (ph::HOURGLASS, Flow),
        "Append" => (ph::ARROWS_MERGE, Flow),
        "DetectEmptyStream" | "DetectLastRow" => (ph::FLAG_CHECKERED, Flow),
        "Delay" => (ph::TIMER, Flow),
        "PipelineExecutor" => (ph::SHUFFLE, Flow),
        "WorkflowExecutor" => (ph::GEAR_SIX, Flow),
        "SimpleMapping" | "MappingInput" | "MappingOutput" | "MultiMapping" => {
            (ph::TREE_STRUCTURE, Flow)
        }
        "MetaInject" | "Injector" => (ph::PLUGS, Flow),
        // Scripting
        "ScriptValueMod" | "SuperScript" | "UserDefinedJavaClass" | "Janino" => (ph::CODE, Script),
        "ExecSql" | "ExecSqlRow" | "DynamicSqlRow" | "ExecProcess" => (ph::TERMINAL_WINDOW, Script),
        "RegexEval" => (ph::FILE_MAGNIFYING_GLASS, Script),
        // Lookups and joins
        "StreamLookup" | "DBLookup" | "FuzzyMatch" | "DimensionLookup" | "CombinationLookup" => {
            (ph::LIST_MAGNIFYING_GLASS, Lookup)
        }
        "MergeJoin" | "JoinRows" | "DBJoin" | "MultiwayMergeJoin" | "XMLJoin" => {
            (ph::INTERSECT, Lookup)
        }
        "MergeRows" | "SortedMerge" => (ph::UNITE, Lookup),
        "TableExists" | "ColumnExists" | "FileExists" | "FileLocked" => (ph::CHECK_SQUARE, Lookup),
        "Rest" | "Http" | "HttpPost" | "WebServiceLookup" | "WebServiceAvailable" => {
            (ph::GLOBE, Lookup)
        }
        // Utility
        "WriteToLog" => (ph::SCROLL, Utility),
        "Mail" => (ph::ENVELOPE, Utility),
        "ZipFile" => (ph::FILE_ZIP, Utility),
        "ProcessFiles" => (ph::FILES, Utility),
        "Validator" | "DatabaseValueValidation" | "CreditCardValidator" | "XSDValidator" => {
            (ph::SEAL_CHECK, Utility)
        }
        "ExecuteTests" => (ph::FLASK, Utility),
        // Other products
        "LanguageModelChat" | "EmbedText" | "TextChunker" => (ph::ROBOT, External),
        _ => return transform_family(id),
    })
}

fn transform_family(id: &str) -> Option<(&'static str, Class)> {
    use Class::*;
    // A product's family first: `Neo4jCypherOutput` is Neo4j's before it
    // is an output.
    for (prefix, glyph) in [
        ("Neo4j", ph::GRAPH),
        ("Beam", ph::CLOUD),
        ("Kafka", ph::BROADCAST),
        ("Jms", ph::BROADCAST),
        ("Salesforce", ph::CLOUD),
    ] {
        if id.starts_with(prefix) {
            return Some((glyph, External));
        }
    }
    for (suffix, picture) in [
        ("BulkLoader", (ph::FLOPPY_DISK, Output)),
        ("Input", (ph::TRAY_ARROW_DOWN, Input)),
        ("Output", (ph::TRAY_ARROW_UP, Output)),
        ("Lookup", (ph::LIST_MAGNIFYING_GLASS, Lookup)),
    ] {
        if id.ends_with(suffix) {
            return Some(picture);
        }
    }
    None
}

/// An action's picture. Hop writes most action types in capitals with
/// underscores, a few newer ones as words.
fn action(id: &str) -> Option<(&'static str, Class)> {
    use Class::*;
    Some(match id {
        // General
        "SPECIAL" => (ph::PLAY, Flow),
        "SUCCESS" => (ph::CHECK_CIRCLE, Flow),
        "ABORT" => (ph::HAND_PALM, Flow),
        "DUMMY" => (ph::CIRCLE, Flow),
        "JOIN" => (ph::GIT_MERGE, Flow),
        "Repeat" => (ph::REPEAT, Flow),
        "EndRepeat" => (ph::STOP_CIRCLE, Flow),
        "PIPELINE" => (ph::SHUFFLE, Flow),
        "WORKFLOW" => (ph::GEAR_SIX, Flow),
        // Conditions
        "FILE_EXISTS" | "FILES_EXIST" => (ph::FILE_MAGNIFYING_GLASS, Lookup),
        "FOLDER_IS_EMPTY" | "FOLDERS_COMPARE" => (ph::FOLDER_OPEN, Lookup),
        "FILE_COMPARE" | "EVAL_FILES_METRICS" => (ph::FILES, Lookup),
        "TABLE_EXISTS" | "COLUMNS_EXIST" | "EVAL_TABLE_CONTENT" | "CHECK_DB_CONNECTIONS" => {
            (ph::LIST_CHECKS, Lookup)
        }
        "SIMPLE_EVAL" => (ph::EQUALS, Lookup),
        "WEBSERVICE_AVAILABLE" | "PING" | "TELNET" => (ph::GLOBE, Lookup),
        "WAIT_FOR_FILE" | "WAIT_FOR_SQL" => (ph::HOURGLASS, Lookup),
        "CHECK_FILES_LOCKED" => (ph::LOCK_KEY, Lookup),
        "XSD_VALIDATOR" | "XML_WELL_FORMED" | "DTD_VALIDATOR" | "MAIL_VALIDATOR" => {
            (ph::SEAL_CHECK, Lookup)
        }
        // File management
        "WRITE_TO_FILE" => (ph::FILE_TEXT, Output),
        "CREATE_FILE" => (ph::FILE_PLUS, Output),
        "CREATE_FOLDER" => (ph::FOLDER_PLUS, Output),
        "DELETE_FILE" | "DELETE_FILES" => (ph::FILE_MINUS, Output),
        "DELETE_FOLDERS" => (ph::FOLDER_MINUS, Output),
        "COPY_FILES" => (ph::COPY, Output),
        "MOVE_FILES" => (ph::ARROWS_LEFT_RIGHT, Output),
        "ZIP_FILE" | "UNZIP" => (ph::FILE_ZIP, Output),
        "ADD_RESULT_FILENAMES" | "DELETE_RESULT_FILENAMES" | "COPY_MOVE_RESULT_FILENAMES" => {
            (ph::FILES, Output)
        }
        "TRUNCATE_TABLES" => (ph::TRASH, Output),
        "DOS_UNIX_CONVERTER" => (ph::TEXT_AA, Output),
        // Scripting
        "SHELL" => (ph::TERMINAL_WINDOW, Script),
        "EVAL" => (ph::CODE, Script),
        "SQL" => (ph::DATABASE, Script),
        "XSLT" => (ph::FILE_CODE, Script),
        // Utility
        "WRITE_TO_LOG" => (ph::SCROLL, Utility),
        "DELAY" => (ph::TIMER, Utility),
        "SET_VARIABLES" => (ph::SLIDERS_HORIZONTAL, Utility),
        "MSGBOX_INFO" => (ph::CHAT_TEXT, Utility),
        "DOCUMENTATION" => (ph::ARTICLE, Utility),
        "RunPipelineTests" => (ph::FLASK, Utility),
        // Mail, transfer and other products
        "MAIL" | "GET_POP" => (ph::ENVELOPE, External),
        "HTTP" => (ph::GLOBE, External),
        "FTP" | "SFTP" => (ph::CLOUD_ARROW_DOWN, External),
        "FTP_PUT" | "SFTPPUT" => (ph::CLOUD_ARROW_UP, External),
        "SNMP_TRAP" | "SEND_NAGIOS_PASSIVE_CHECK" => (ph::BELL, External),
        _ => {
            return [
                ("NEO4J_", (ph::GRAPH, External)),
                ("DATABRICKS_", (ph::CLOUD, External)),
                ("PGP_", (ph::LOCK_KEY, Utility)),
            ]
            .into_iter()
            .find(|(prefix, _)| id.starts_with(prefix))
            .map(|(_, picture)| picture);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_type_has_its_picture_and_class() {
        let filter = of(Kind::Pipeline, "FilterRows");
        assert_eq!(
            (filter.glyph, filter.class),
            (ph::FUNNEL, Some(Class::Flow))
        );
        let start = of(Kind::Workflow, "SPECIAL");
        assert_eq!((start.glyph, start.class), (ph::PLAY, Some(Class::Flow)));
        // The same word is a different thing in the other kind of file.
        assert_eq!(of(Kind::Workflow, "FilterRows").class, None);
    }

    #[test]
    fn a_family_is_told_by_its_product_or_by_what_it_does() {
        assert_eq!(of(Kind::Pipeline, "MongoDbInput").class, Some(Class::Input));
        assert_eq!(
            of(Kind::Pipeline, "ParquetFileOutput").class,
            Some(Class::Output)
        );
        assert_eq!(
            of(Kind::Pipeline, "PGBulkLoader").class,
            Some(Class::Output)
        );
        // The product wins over the suffix.
        assert_eq!(
            of(Kind::Pipeline, "Neo4jCypherOutput").class,
            Some(Class::External)
        );
        assert_eq!(
            of(Kind::Workflow, "NEO4J_INDEX").class,
            Some(Class::External)
        );
    }

    #[test]
    fn an_unknown_type_wears_the_generic_picture_in_its_kinds_colour() {
        let kind = Color32::from_rgb(1, 2, 3);
        let transform = of(Kind::Pipeline, "NotInventedYet");
        assert_eq!((transform.glyph, transform.class), (ph::CUBE, None));
        assert_eq!(transform.colour(kind), kind);
        let action = of(Kind::Workflow, "NOT_INVENTED");
        assert_eq!((action.glyph, action.class), (ph::PUZZLE_PIECE, None));
        // A known one wears its class's colour whatever the kind's is.
        assert_eq!(
            of(Kind::Pipeline, "TableInput").colour(kind),
            Class::Input.colour()
        );
    }

    #[test]
    fn what_reads_and_what_writes_the_same_thing_wear_different_pictures() {
        for (input, output) in [
            ("TableInput", "TableOutput"),
            ("TextFileInput", "TextFileOutput"),
            ("JsonInput", "JsonOutput"),
            ("ExcelInput", "TypeExitExcelWriterTransform"),
            ("GetVariable", "SetVariable"),
            ("MongoDbInput", "MongoDbOutput"),
            ("TableInput", "PGBulkLoader"),
        ] {
            assert_ne!(
                of(Kind::Pipeline, input).glyph,
                of(Kind::Pipeline, output).glyph,
                "{input} and {output}"
            );
        }
        // A workflow inside a workflow is not the generic action.
        assert_ne!(
            of(Kind::Workflow, "WORKFLOW").glyph,
            of(Kind::Workflow, "NOT_INVENTED").glyph
        );
    }

    #[test]
    fn two_classes_never_share_a_colour() {
        let all = [
            Class::Input,
            Class::Output,
            Class::Transform,
            Class::Flow,
            Class::Script,
            Class::Lookup,
            Class::Utility,
            Class::External,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.colour(), b.colour(), "{a:?} and {b:?}");
            }
        }
    }
}

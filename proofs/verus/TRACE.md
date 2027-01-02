# Proof traceability table (generated)

One row per registered law model. Read left to right to check a claim:
the model file, the shipped function its guards name, the source test that
isolates it, the mutation row that must go red, and the gate entry that
fails when any of them moves.

This file is derived output — do not hand-edit it. Regenerate with
`harness/verus-trace-gen.sh`; the gate diffs the committed page against a
fresh run (`harness/verus-trace-gen.sh:sh2perl/proofs/verus/TRACE.md`), so a
stale row fails on the run that makes it stale. Detail for any row lives in
`<model>_sync.txt` (pins and guards) and `harness/pin-mutations.tsv` (the
patch), and the argument lives in `README.md` and `VERUS.md`.

Legend: **verified** = the pinned count the gate asserts; **shipped
functions** = source functions the model's guard arm names; **source
test(s)** = MAPPED pin targets, executed by the generator and by the gate;
**mutation row(s)** = rows in `harness/pin-mutations.tsv` whose test filter
must go red; **gate entry** = the `MODELS` entry (`file.rs:count:rlimit`).

| # | Law model | Verified | Shipped function(s) | Source test(s) (MAPPED) | Mutation row(s) | Gate entry |
|---|---|---|---|---|---|---|
| 1 | `analysis.rs` | 54 | — | 8 MAPPED tests (`a_capture_marks_the_runtime`, `a_runtime_free_verdict_covers_the_whole_program`, `a_shell_out_marks_the_runtime`, …) | `analysis.control_flow_claims_nothing` | `analysis.rs:54:40` |
| 2 | `append_store.rs` | 20 | — | 7 MAPPED tests (`append_in_counted_loop_becomes_store`, `break_vetoes`, `nonempty_init_vetoes`, …); 2 UNMIRRORED | — | `append_store.rs:20:40` |
| 3 | `arith_cmdsub.rs` | 30 | 6 functions (`capture_of`, `lift_args`, `lift_guarded`, …) | 9 MAPPED tests (`an_array_element_operand_still_parses_natively`, `a_compound_substitution_is_not_lifted`, `nested_arithmetic_is_left_to_arith_bind`, …) | — | `arith_cmdsub.rs:30:40` |
| 4 | `arith_folds.rs` | 11 | — | 5 MAPPED tests (`a_nonzero_subtraction_is_not_folded`, `one_mul_is_the_identity`, `zero_add_is_the_identity`, …); 2 UNMIRRORED | `arith_folds.zero_add_identity` | `arith_folds.rs:11:40` |
| 5 | `arith_forms.rs` | 15 | — | 12 MAPPED tests (`double_paren_comma_list_lowered`, `let_multiple_forms_emit_multiple_assigns`, `let_in_nested_block_rewrites_recursively`, …) | — | `arith_forms.rs:15:40` |
| 6 | `array_len_fold.rs` | 10 | `fold`, `is_plain_ident`, `transform` | 7 MAPPED tests (`annotation_arity_is_kept`, `hash_name_list_count_folds_to_array_len`, `non_empty_length_is_kept`, …) | — | `array_len_fold.rs:10:40` |
| 7 | `c_decl_coverage.rs` | 54 | — | 9 MAPPED tests (`an_array_element_target_is_not_a_scalar_write`, `expr_position_assign_routes_to_the_variable`, `an_elsif_condition_assignment_is_seen`, …) | — | `c_decl_coverage.rs:54:40` |
| 8 | `c_process_subst.rs` | 16 | `emit_ps_cleanup` | `the_tmp_cleanup_recognises_the_seq_temp`; 5 UNMIRRORED | — | `c_process_subst.rs:16:40` |
| 9 | `capture_folds.rs` | 26 | — | 11 MAPPED tests (`chain_status_loss_refuses`, `multi_word_echo_joins_with_a_space`, `frontend_constant_echo_capture_folds`, …) | — | `capture_folds.rs:26:40` |
| 10 | `capture_node_fold.rs` | 20 | `expr_reads_exit_status`, `run_program`, `stmt_reads_exit_status` | 6 MAPPED tests (`folds_nested_inside_an_interpolated_word`, `folds_the_call_form_to_the_node`, `is_idempotent_on_the_node_form`, …) | — | `capture_node_fold.rs:20:40` |
| 11 | `case_lowering.rs` | 29 | — | 13 MAPPED tests (`alternations_split_into_ored_conditions`, `arith_subject_binds_text_form`, `glob_clause_lowers_via_globmatch_on_accepting_target`, …); 1 UNMIRRORED | — | `case_lowering.rs:29:40` |
| 12 | `cat_heredoc.rs` | 13 | `body_has_expansion`, `lift_stmt`, `literal_cat_heredoc` | 5 MAPPED tests (`interpolating_body_with_expansion_refuses`, `a_quoted_body_keeps_dollar_text`, `quoted_literal_heredoc_lifts_to_output`, …) | — | `cat_heredoc.rs:13:40` |
| 13 | `const_cmp_folds.rs` | 14 | — | 7 MAPPED tests (`refuses_command_style`, `refuses_dynamic_and_mixed_operands`, `folds_equal_literals`, …) | — | `const_cmp_folds.rs:14:40` |
| 14 | `const_status_cond.rs` | 35 | 5 functions (`rewrite_list`, `status_const`, `status_stmt`, …) | 9 MAPPED tests (`if_with_elsif_arms_is_refused`, `if_false_prefixes_the_else_branch`, `if_negated_true_collapses_to_status_zero`, …) | — | `const_status_cond.rs:35:60` |
| 15 | `copy_propagation.rs` | 63 | `site` | 7 MAPPED tests (`folds_copy_rhs`, `folds_read_after_def`, `folds_both_reads_in_one_stmt`, …) | `copy_propagation.getvar_arm_disabled` | `copy_propagation.rs:63:40` |
| 16 | `counted_arith_forinit.rs` | 12 | — | 6 MAPPED tests (`continue_in_body_vetoes`, `expr_incdec_step_recovers`, `prefix_incdec_step_recovers`, …); 2 UNMIRRORED | — | `counted_arith_forinit.rs:12:40` |
| 17 | `counted_while_forinit.rs` | 17 | — | 11 MAPPED tests (`the_mentions_guard_refuses_a_condition_that_never_reads_the_counter`, `arith_wrapped_step_folds`, `binop_step_still_folds`, …) | `counted_while_forinit.step_stays_in_body` | `counted_while_forinit.rs:17:40` |
| 18 | `dead_store_elim.rs` | 45 | `has_dynamic_write`, `is_dynamic_write_call`, `is_shell_implicit` | 6 MAPPED tests (`a_dynamic_write_freezes_the_whole_program`, `implicit_shell_var_store_is_never_dead`, `an_impure_rhs_is_kept`, …) | `dead_store_elim.shell_implicit` | `dead_store_elim.rs:45:40` |
| 19 | `direct_calls.rs` | 19 | `extract_call`, `is_defined_pure_function`, `transform_stmt` | `rewrites_capture_of_a_single_definition`, `refuses_capture_of_a_redefined_function`; 5 UNMIRRORED | — | `direct_calls.rs:19:40` |
| 20 | `echo_fold_output.rs` | 31 | 6 functions (`constant_echo`, `echo_esc`, `echo_esc_cut`, …) | 6 MAPPED tests (`dash_e_unescapes`, `dynamic_output_keeps_the_expression`, `echo_esc_matches_bash_common_cases`, …) | — | `echo_fold_output.rs:31:40` |
| 21 | `echo_return.rs` | 65 | — | 6 MAPPED tests (`if_arms_lift`, `impure_body_refuses`, `pipeline_last_stage_echoes_the_value`, …); 5 UNMIRRORED | 11 rows (`echo_return.bare_return_gate`, `echo_return.bare_return_not_echo`, …) | `echo_return.rs:65:40` |
| 22 | `elim_trio.rs` | 22 | — | 8 MAPPED tests (`a_false_dowhile_becomes_its_body`, `a_literal_false_condition_keeps_the_else_branch`, `a_literal_true_condition_keeps_the_then_branch`, …) | — | `elim_trio.rs:22:40` |
| 23 | `elseif_flatten.rs` | 22 | — | `a_bare_nested_if_chain_flattens_fully`, `else_if_becomes_an_elsif`, `an_else_with_extra_statements_keeps_its_nesting` | — | `elseif_flatten.rs:22:40` |
| 24 | `escape_classes.rs` | 14 | — | 4 MAPPED tests (`a_dynamic_key_array_stays_in_the_store`, `a_literal_keyed_array_is_a_native_array`, `a_plain_scalar_in_one_scope_is_local`, …); 3 UNMIRRORED | — | `escape_classes.rs:14:40` |
| 25 | `exec_call_fold.rs` | 8 | — | 4 MAPPED tests (`arrow_body_exec_folds_to_the_call_form`, `payload_bearing_exec_refuses`, `ps_tmp_cleanup_keeps_its_carrier`, …); 1 UNMIRRORED | — | `exec_call_fold.rs:8:40` |
| 26 | `f32_narrow.rs` | 10 | — | 6 MAPPED tests (`dyadic_hazard_refuses`, `literal_fold_exact_narrows`, `modulo_is_not_an_exact_form`, …); 1 UNMIRRORED | — | `f32_narrow.rs:10:40` |
| 27 | `fbdev_gpu_elim.rs` | 21 | `as_gpu_op`, `elim_vec`, `is_duplicate` | 7 MAPPED tests (`handles_empty_list`, `is_idempotent`, `keeps_different_payloads`, …) | — | `fbdev_gpu_elim.rs:21:40` |
| 28 | `frontend_capture_fold.rs` | 18 | `fold_expr`, `fold_stmts` | 4 MAPPED tests (`a_constant_echo_capture_folds_to_its_output`, `an_echo_with_a_flag_keeps_the_capture`, `a_real_command_keeps_the_capture`, …); 1 UNMIRRORED | — | `frontend_capture_fold.rs:18:40` |
| 29 | `frontend_int_lift.rs` | 33 | `arith_eval`, `arith_is_int`, `count_writes` | 5 MAPPED tests (`a_float_spelling_is_not_an_int`, `an_int_typed_literal_becomes_an_int_node`, `a_literal_arithmetic_expression_folds_exactly`, …); 2 UNMIRRORED | — | `frontend_int_lift.rs:33:40` |
| 30 | `fs_cmd_lift.rs` | 31 | 4 functions (`lift_stmt`, `offered`, `plain_word`, …) | 7 MAPPED tests (`refuses_dynamic_and_unmodelled_shapes`, `lifts_static_rm_mkdir_touch`, `the_lift_is_idempotent`, …) | — | `fs_cmd_lift.rs:31:60` |
| 31 | `fs_lift.rs` | 26 | `offered`, `tokens`, `var_read` | 4 MAPPED tests (`literal_paths_lift`, `minus_n_lifts_one_operand`, `quoted_vars_lift_to_same_file`, …) | — | `fs_lift.rs:26:60` |
| 32 | `function_purity.rs` | 41 | — | 6 MAPPED tests (`a_capture_argument_taints_a_pure_call`, `a_shell_out_body_is_impure`, `an_echo_body_is_emulable`, …); 1 UNMIRRORED | — | `function_purity.rs:41:40` |
| 33 | `glob_match_real.rs` | 4 | — | — | — | `glob_match_real.rs:4:40` |
| 34 | `hoist_loop_invariants.rs` | 30 | — | 10 MAPPED tests (`refuses_accumulator`, `hoists_invariant_from_body`, `refuses_foreach_counter_read`, …); 1 UNMIRRORED | — | `hoist_loop_invariants.rs:30:40` |
| 35 | `i32_bounds_sync.rs` | 17 | `arith_abs_bound`, `arith_is_i32` | 4 MAPPED tests (`composed_bound_over_i32_is_refused`, `in_range_compound_is_marked`, `node_predicate_agrees_with_statement_verdict`, …) | — | `i32_bounds_sync.rs:17:40` |
| 36 | `inline_pure_fns.rs` | 15 | — | — (3 UNMIRRORED) | — | `inline_pure_fns.rs:15:40` |
| 37 | `interp_lit_merge.rs` | 24 | — | 6 MAPPED tests (`merges_preexisting_adjacent_lits`, `refuses_command_style`, `folds_frozen_literal_expr_part_and_merges`, …); 1 UNMIRRORED | — | `interp_lit_merge.rs:24:40` |
| 38 | `isolate_accumulate.rs` | 29 | — | 8 MAPPED tests (`carried_temp_blocks`, `temp_chain_collapses`, `control_flow_blocks`, …); 1 UNMIRRORED | 7 rows (`isolate_accumulate.movable_rhs`, `isolate_accumulate.ordered_defs`, …) | `isolate_accumulate.rs:29:40` |
| 39 | `lane_private.rs` | 62 | — | 9 MAPPED tests (`acc_written_in_chain_vetoes`, `call_in_chain_vetoes`, `cast_wrapped_collatz_classifies`, …) | 7 rows (`lane_private.acc_write_recording`, `lane_private.cast_peel`, …) | `lane_private.rs:62:40` |
| 40 | `lifetime.rs` | 73 | — | 13 MAPPED tests (`arith_assign_is_def`, `arrow_body_after_expr_span`, `declare_counts_as_def`, …) | — | `lifetime.rs:73:40` |
| 41 | `list_folds.rs` | 12 | — | 6 MAPPED tests (`empty_expansion_is_refused`, `echo_arg_fans_out`, `glob_magic_pattern_is_kept`, …) | — | `list_folds.rs:12:40` |
| 42 | `loop_int_lift.rs` | 23 | — | 6 MAPPED tests (`lifts_int_typed_loop`, `lifts_when_the_body_is_arithmetic`, `refuses_leading_zero_and_non_decimal`, …); 3 UNMIRRORED | 4 rows (`loop_int_lift.leading_zero`, `loop_int_lift.lifted_value_off_by_one`, …) | `loop_int_lift.rs:23:40` |
| 43 | `loop_opt.rs` | 21 | — | 8 MAPPED tests (`invariant_arith_hoists_counter_arith_stays`, `clobbered_target_blocks_hoist`, `counter_dependent_derived_blocks_only_itself`, …) | `loop_opt.hoist_disabled` | `loop_opt.rs:21:40` |
| 44 | `maskable.rs` | 89 | — | 6 MAPPED tests (`bare_is_inf`, `const_dividends`, `linear_threshold_math`, …); 1 UNMIRRORED | — | `maskable.rs:89:200` |
| 45 | `method_lowerings.rs` | 29 | — | — (12 UNMIRRORED) | — | `method_lowerings.rs:29:40` |
| 46 | `not_folds.rs` | 13 | — | 5 MAPPED tests (`folds_double_not`, `flips_negated_comparison`, `flips_ordering_comparisons`, …); 1 UNMIRRORED | — | `not_folds.rs:13:40` |
| 47 | `numeric_observed.rs` | 10 | — | 4 MAPPED tests (`array_chain_reaches_downstream_scalars`, `numeric_sink_param_is_numeric`, `atoll_only_scalar_is_numeric`, …); 2 UNMIRRORED | — | `numeric_observed.rs:10:40` |
| 48 | `numstr.rs` | 11 | — | 5 MAPPED tests (`noncanonical_literal_disqualifies`, `omitted_arg_disqualifies_param`, `pinned_verdicts_survive`, …) | — | `numstr.rs:11:40` |
| 49 | `optimize.rs` | 17 | — | 9 MAPPED tests (`dce_keeps_store_read_only_by_a_baked_index_name`, `index_name_refs_reads_baked_index_vars`, `const_prop_folds_straight_line_arith_read`, …) | — | `optimize.rs:17:40` |
| 50 | `process_subst.rs` | 32 | — | 7 MAPPED tests (`pin_process_in_materializes_to_temp_file`, `pin_process_in_preserves_consumer_input`, `pin_process_out_materializes_to_temp_file`, …) | — | `process_subst.rs:32:200` |
| 51 | `redundant_store_elim.rs` | 53 | `drop_redundant`, `scalar_pure_assign`, `stmt_reads` | 5 MAPPED tests (`drops_store_with_no_read_between`, `keeps_store_read_via_arith`, `keeps_store_read_via_ext_node_field`, …); 2 UNMIRRORED | — | `redundant_store_elim.rs:53:80` |
| 52 | `restructure.rs` | 20 | — | 8 MAPPED tests (`backward_goto_becomes_while`, `nested_goto_through_block_wrapper_does_not_escape`, `empty_list_noop`, …) | `restructure.tail_dropped` | `restructure.rs:20:40` |
| 53 | `run_spec.rs` | 35 | 11 functions (`execable_builtin`, `execable_echo_argv`, `heredoc_param`, …) | 22 MAPPED tests (`a_bare_literal_command_is_a_run_without_stdin`, `a_branch_may_exec_the_builtins_that_are_programs`, `a_bash_builtin_head_is_refused`, …) | `run_spec.dup_stdout_refused` | `run_spec.rs:35:40` |
| 54 | `scc.rs` | 21 | — | 6 MAPPED tests (`capture_is_a_call_edge`, `acyclic_chain_is_singletons`, `self_recursion_is_scc_of_one`, …); 2 UNMIRRORED | — | `scc.rs:21:40` |
| 55 | `seq_range.rs` | 11 | — | 8 MAPPED tests (`body_write_disqualifies`, `descending_seq_is_an_empty_range`, `huge_range_disqualifies`, …) | — | `seq_range.rs:11:40` |
| 56 | `shir_native_chain.rs` | 21 | — | `cd_chains_keep_their_dedicated_renderers`, `non_statement_elements_refuse_the_chain_rewrite`; 2 UNMIRRORED | `shir_native_chain.cd_lead` | `shir_native_chain.rs:21:40` |
| 57 | `shir_native_command_noop_cond.rs` | 25 | — | 9 MAPPED tests (`pin_a_block_inner_is_refused`, `pin_a_command_without_a_redirect_is_refused`, `pin_a_dynamic_target_is_a_guess`, …) | — | `shir_native_command_noop_cond.rs:25:40` |
| 58 | `shir_native_command_v.rs` | 19 | — | 11 MAPPED tests (`pin_a_condition_without_devnull_keeps_the_shell_out`, `pin_a_file_redirect_keeps_the_shell_out`, `pin_a_known_command_is_status_zero`, …) | — | `shir_native_command_v.rs:19:40` |
| 59 | `shir_native_constant_pipeline.rs` | 16 | — | 10 MAPPED tests (`pin_a_multi_statement_stage_keeps_the_shell_out`, `pin_a_non_call_stage_keeps_the_shell_out`, `pin_a_non_pipeline_keeps_the_shell_out`, …) | — | `shir_native_constant_pipeline.rs:16:40` |
| 60 | `shir_native_echo.rs` | 26 | `decode_echo_escapes` | 8 MAPPED tests (`pin_e_decodes_escapes`, `pin_glob_word_refused`, `pin_n_clears_the_newline`, …) | 4 rows (`shir_native_echo.printf_escape_newline`, `shir_native_echo.printf_format_first`, …) | `shir_native_echo.rs:26:40` |
| 61 | `shir_native_f1.rs` | 74 | — | 11 MAPPED tests (`pin_head_beyond_the_last_line_adds_a_newline`, `pin_head_one_line`, `pin_head_zero_is_empty`, …) | — | `shir_native_f1.rs:74:40` |
| 62 | `shir_native_files_invariant.rs` | 38 | — | 9 MAPPED tests (`pin_append_is_not_recorded`, `pin_echo_two_words`, `pin_empty_echo_content`, …) | — | `shir_native_files_invariant.rs:38:40` |
| 63 | `shir_native_perl_emit.rs` | 35 | `transform` | 7 MAPPED tests (`pin_dollar_question_word_stays_literal`, `pin_first_argument_is_first`, `pin_ne_bad_suffix_refused`, …) | 4 rows (`shir_native_perl_emit.dollar_question_escape`, `shir_native_perl_emit.escaping_law`, …) | `shir_native_perl_emit.rs:35:40` |
| 64 | `shir_native_pipelines.rs` | 211 | — | 48 MAPPED tests (`pin_both_numeric_flags_are_accepted_where_the_shell_refuses`, `pin_comm_common_prefix_line`, `pin_comm_disjoint_files_are_silent`, …); 2 UNMIRRORED | — | `shir_native_pipelines.rs:211:40` |
| 65 | `shir_native_redirect.rs` | 21 | — | 8 MAPPED tests (`pin_append_not_a_write_fold`, `pin_dynamic_target_refused`, `echo_e_decodes_escapes`, …) | — | `shir_native_redirect.rs:21:40` |
| 66 | `shir_native_status_folds.rs` | 72 | `transform_stmt` | 23 MAPPED tests (`pin_bash_script_args`, `pin_declare_lower`, `pin_declare_upper`, …) | 23 rows (`shir_native_status_folds.bash_script_count`, `shir_native_status_folds.declare_lower`, …) | `shir_native_status_folds.rs:72:40` |
| 67 | `slice_identity.rs` | 10 | — | 7 MAPPED tests (`length_absent_to_end_folds_at_zero`, `empty_offset_means_zero_and_folds`, `zero_offset_empty_length_folds_to_plain_read`, …) | — | `slice_identity.rs:10:40` |
| 68 | `split_set.rs` | 14 | — | 4 MAPPED tests (`splits_set_into_two_partitions`, `disabled_by_default`, `refuses_iterated_set`, …); 1 UNMIRRORED | — | `split_set.rs:14:40` |
| 69 | `status_reads.rs` | 28 | — | 11 MAPPED tests (`bare_exit_reads_the_status`, `a_store_overwritten_before_any_read_is_dead`, `each_read_keeps_the_store_it_observes`, …) | `status_reads.exit_stores`, `status_reads.output_stores` | `status_reads.rs:28:40` |
| 70 | `str_chop_cursor.rs` | 17 | — | 11 MAPPED tests (`refuses_when_s_is_an_appended_array`, `gate_requires_c_target`, `off_name_avoids_collision`, …) | — | `str_chop_cursor.rs:17:40` |
| 71 | `str_splice_fold.rs` | 11 | — | 8 MAPPED tests (`refuses_different_bases`, `two_slice_interpolate_is_idempotent_after_folding`, `refuses_non_identifier_base`, …); 1 UNMIRRORED | — | `str_splice_fold.rs:11:40` |
| 72 | `stray_reserved_word.rs` | 14 | `exec_name`, `stray_reserved_word`, `syntax_error_exit` | `stray_braceclose_is_caught`, `quoted_and_ordinary_words_are_untouched`, `stray_parenclose_keeps_prefix_and_exits_2` | — | `stray_reserved_word.rs:14:40` |
| 73 | `string_folds.rs` | 11 | — | 5 MAPPED tests (`empty_default_folds_to_plain_read`, `single_literal_interpolate_folds_to_str`, `array_homed_names_refuse`, …) | — | `string_folds.rs:11:40` |
| 74 | `strip.rs` | 38 | — | 4 MAPPED tests (`forinit_lowers_to_while_with_step_and_continue_splice`, `the_continue_verdict_separates_continue_from_break`, `a_continue_inside_an_if_arm_gets_the_step`, …) | 5 rows (`strip.continue_verdict`, `strip.nested_fallback`, …) | `strip.rs:38:40` |
| 75 | `ternary_desugar.rs` | 5 | — | `the_two_branches_are_preserved`, `testarith_normalizes_to_the_arith_call` | `ternary_desugar.is_test_string` | `ternary_desugar.rs:5:40` |
| 76 | `test_folds.rs` | 7 | — | `self_comparisons_of_false_ops_fold_false`, `self_comparisons_of_true_ops_fold_true`; 2 UNMIRRORED | — | `test_folds.rs:7:40` |
| 77 | `test_lowering.rs` | 25 | `not_wrap` | 5 MAPPED tests (`negated_affix_not_carries_primitive_on_both_sides`, `glob_affix_tests_lower_to_primitives`, `nonempty_tests_lower_to_string_ne`, …) | — | `test_lowering.rs:25:40` |
| 78 | `text_filter_lift.rs` | 30 | `lift_stmt`, `offered`, `walk_stmt` | `refusals_keep_the_spawn`, `static_literal_pipelines_lift`; 1 UNMIRRORED | — | `text_filter_lift.rs:30:60` |
| 79 | `textop_folds.rs` | 15 | — | 5 MAPPED tests (`a_slashed_operand_stays_a_path_name`, `param_case_lower`, `param_case_upper`, …) | — | `textop_folds.rs:15:40` |
| 80 | `type_query.rs` | 17 | 4 functions (`classify`, `collect_functions`, `transform`, …) | 7 MAPPED tests (`type_of_true_builtin_answers`, `type_of_external_stays_unchanged`, `type_flag_forms_stay_unchanged`, …); 2 UNMIRRORED | — | `type_query.rs:17:40` |
| 81 | `typeset_attrs.rs` | 29 | `apply_attributes`, `is_plain_name`, `strict_int` | 6 MAPPED tests (`a_canonical_decimal_integer_folds_to_the_literal`, `an_expanded_rhs_refuses_rather_than_guessing`, `integer_attribute_makes_later_assignments_arithmetic`, …) | — | `typeset_attrs.rs:29:40` |
| 82 | `uae_terminators.rs` | 33 | `has_break`, `loop_escapes`, `run` | 12 MAPPED tests (`pin_break_call_escapes`, `pin_break_stops_the_list`, `pin_case_break_escapes`, …) | 5 rows (`uae_terminators.escape_walk`, `uae_terminators.forinit_arm`, …) | `uae_terminators.rs:33:40` |
| 83 | `used_before_decl.rs` | 15 | — | 7 MAPPED tests (`branch_both_sides_define_is_clean`, `branch_meet_suppresses_when_one_side_undefs`, `function_capture_of_top_level_is_clean`, …); 1 UNMIRRORED | — | `used_before_decl.rs:15:40` |

## Totals

- registered (synced) law models: **83**
- verified obligations asserted by the gate: **2373**
- source tests executed as pins: **613** MAPPED (distinct tests)
- pins with no isolating source test: **72** UNMIRRORED
- mutation rows over synced models: **82**

## Gated by count only (no `SYNCS` line)

These models have a `MODELS` entry, so the gate asserts their verified
count, but no `SYNCS` line, so no generator re-derives their pins or
guards. A rename inside one of them is caught only when the count moves.
Some already have a `*_sync.txt` manifest (their generated tests run), but
the gate does not diff it. They are not in the table above; to register
one, add a guard arm and a `SYNCS` line (see tranche 34 in `VERUS.md`).

- `affix_strip_fold.rs` — `affix_strip_fold.rs:52:40`
- `append_trailing_newline_spec.rs` — `append_trailing_newline_spec.rs:9:40`
- `arith_identity.rs` — `arith_identity.rs:19:60`
- `arith_identity_real.rs` — `arith_identity_real.rs:11:40`
- `arith_text.rs` — `arith_text.rs:3:40`
- `background_decide.rs` — `background_decide.rs:27:40`
- `bad_substitution.rs` — `bad_substitution.rs:3:40`
- `bc_float_clean.rs` — `bc_float_clean.rs:32:40`
- `bigint_range.rs` — `bigint_range.rs:82:400`
- `builtin_lift.rs` — `builtin_lift.rs:12:40`
- `c_arith_guard.rs` — `c_arith_guard.rs:15:40`
- `c_arr_cap.rs` — `c_arr_cap.rs:13:40`
- `c_assoc_array.rs` — `c_assoc_array.rs:54:40`
- `c_buf_copy.rs` — `c_buf_copy.rs:14:40`
- `c_capture_wrap.rs` — `c_capture_wrap.rs:16:40`
- `c_checked_arith.rs` — `c_checked_arith.rs:18:40`
- `c_dec_str.rs` — `c_dec_str.rs:26:40`
- `c_eqne_emit.rs` — `c_eqne_emit.rs:11:40`
- `c_eval_inline.rs` — `c_eval_inline.rs:20:40`
- `c_expand_order.rs` — `c_expand_order.rs:36:40`
- `c_int_helpers.rs` — `c_int_helpers.rs:69:40`
- `c_join_ifs.rs` — `c_join_ifs.rs:73:40`
- `c_let_scope.rs` — `c_let_scope.rs:38:40`
- `c_op_promote.rs` — `c_op_promote.rs:15:40`
- `c_printf_v.rs` — `c_printf_v.rs:22:40`
- `c_redirect.rs` — `c_redirect.rs:46:40`
- `c_sparse_array.rs` — `c_sparse_array.rs:45:40`
- `c_str_helpers.rs` — `c_str_helpers.rs:103:40`
- `c_str_lit.rs` — `c_str_lit.rs:19:40`
- `c_subscript.rs` — `c_subscript.rs:37:40`
- `c_unset_scalar.rs` — `c_unset_scalar.rs:27:40`
- `c_vbuf.rs` — `c_vbuf.rs:39:40`
- `c_width_store.rs` — `c_width_store.rs:20:40`
- `c_write_arm.rs` — `c_write_arm.rs:17:40`
- `capture_trim_one_newline_spec.rs` — `capture_trim_one_newline_spec.rs:8:40`
- `case_lowering_real.rs` — `case_lowering_real.rs:19:40`
- `cat_read.rs` — `cat_read.rs:18:40`
- `collect_array_names_spec.rs` — `collect_array_names_spec.rs:18:40`
- `collect_scalar_writes_spec.rs` — `collect_scalar_writes_spec.rs:41:40`
- `const_str_cmp_fold_real.rs` — `const_str_cmp_fold_real.rs:13:40`
- `dead_fn_elim.rs` — `dead_fn_elim.rs:25:40`
- `definedor_hoist.rs` — `definedor_hoist.rs:9:40`
- `div_mod_pow2.rs` — `div_mod_pow2.rs:32:60`
- `else_if_flatten_real.rs` — `else_if_flatten_real.rs:15:40`
- `escape_classes_real.rs` — `escape_classes_real.rs:14:40`
- `expand_tr_set_spec.rs` — `expand_tr_set_spec.rs:24:40`
- `f32_narrow_real.rs` — `f32_narrow_real.rs:25:40`
- `fbdev_gpu.rs` — `fbdev_gpu.rs:17:60`
- `fbdev_gpu_batch.rs` — `fbdev_gpu_batch.rs:36:60`
- `fbdev_gpu_calls.rs` — `fbdev_gpu_calls.rs:20:60`
- `for_recovery.rs` — `for_recovery.rs:26:60`
- `frontend_types.rs` — `frontend_types.rs:2:40`
- `fs_predicate_real.rs` — `fs_predicate_real.rs:3:40`
- `function_purity_real.rs` — `function_purity_real.rs:9:40`
- `fuse_fill_consume.rs` — `fuse_fill_consume.rs:37:40`
- `grep_literal_fold.rs` — `grep_literal_fold.rs:37:40`
- `grep_o.rs` — `grep_o.rs:19:40`
- `grep_pcre.rs` — `grep_pcre.rs:47:60`
- `i32_emit.rs` — `i32_emit.rs:20:40`
- `lifetime_real.rs` — `lifetime_real.rs:9:40`
- `literal_text_spec.rs` — `literal_text_spec.rs:13:40`
- `loop_return_lift.rs` — `loop_return_lift.rs:22:40`
- `lower_text_cmd_spec.rs` — `lower_text_cmd_spec.rs:10:40`
- `merge_init_assignments.rs` — `merge_init_assignments.rs:15:40`
- `normalize_frontend_constructs_spec.rs` — `normalize_frontend_constructs_spec.rs:21:40`
- `not_identity_real.rs` — `not_identity_real.rs:14:40`
- `numeric_observed_real.rs` — `numeric_observed_real.rs:24:40`
- `numstr_real.rs` — `numstr_real.rs:13:40`
- `optimize_fold.rs` — `optimize_fold.rs:23:40`
- `optimize_stmts.rs` — `optimize_stmts.rs:8:40`
- `param_default_real.rs` — `param_default_real.rs:29:40`
- `param_var_spec.rs` — `param_var_spec.rs:5:40`
- `parse_find_args_spec.rs` — `parse_find_args_spec.rs:8:40`
- `perl_str_escape.rs` — `perl_str_escape.rs:17:40`
- `pipeline_compose.rs` — `pipeline_compose.rs:54:40`
- `py_globals.rs` — `py_globals.rs:3:40`
- `refusal_identity.rs` — `refusal_identity.rs:15:40`
- `run_spec_real.rs` — `run_spec_real.rs:50:40`
- `scc_real.rs` — `scc_real.rs:7:40`
- `scoped_hoist.rs` — `scoped_hoist.rs:21:40`
- `scoped_hoist_real.rs` — `scoped_hoist_real.rs:18:40`
- `seq_range_bounds.rs` — `seq_range_bounds.rs:2:40`
- `seq_range_for_real.rs` — `seq_range_for_real.rs:13:40`
- `shir_native_cond.rs` — `shir_native_cond.rs:10:40`
- `shir_native_find_ls.rs` — `shir_native_find_ls.rs:18:40`
- `shir_native_herestring.rs` — `shir_native_herestring.rs:20:40`
- `shir_native_oracle.rs` — `shir_native_oracle.rs:3:40`
- `shir_native_quoting.rs` — `shir_native_quoting.rs:19:40`
- `shir_native_test_render.rs` — `shir_native_test_render.rs:15:40`
- `shir_native_while_multi.rs` — `shir_native_while_multi.rs:9:40`
- `shir_pipeline_native.rs` — `shir_pipeline_native.rs:25:60`
- `split_fold.rs` — `split_fold.rs:41:40`
- `split_fold_real.rs` — `split_fold_real.rs:27:40`
- `split_inplace.rs` — `split_inplace.rs:29:40`
- `split_inplace_real.rs` — `split_inplace_real.rs:23:40`
- `split_set_real.rs` — `split_set_real.rs:42:40`
- `status_reads_real.rs` — `status_reads_real.rs:11:40`
- `status_reads_traversal.rs` — `status_reads_traversal.rs:70:40`
- `str_splice_fold_real.rs` — `str_splice_fold_real.rs:19:40`
- `streaming_line_count_spec.rs` — `streaming_line_count_spec.rs:7:40`
- `string_accumulator.rs` — `string_accumulator.rs:22:40`
- `string_accumulator_real.rs` — `string_accumulator_real.rs:17:40`
- `strip_real.rs` — `strip_real.rs:6:40`
- `sync_ok_loops.rs` — `sync_ok_loops.rs:39:40`
- `terminator_binop.rs` — `terminator_binop.rs:19:40`
- `test_lowering_stmt.rs` — `test_lowering_stmt.rs:18:60`
- `text_capture_fold.rs` — `text_capture_fold.rs:43:40`
- `text_filter_lift_real.rs` — `text_filter_lift_real.rs:12:40`
- `text_ops_decisions_spec.rs` — `text_ops_decisions_spec.rs:17:40`
- `text_ops_field_spec.rs` — `text_ops_field_spec.rs:24:40`
- `text_ops_planner.rs` — `text_ops_planner.rs:11:40`
- `trap_exit_real.rs` — `trap_exit_real.rs:29:40`
- `try_lower_cat_pipe_spec.rs` — `try_lower_cat_pipe_spec.rs:9:40`
- `try_lower_chain_spec.rs` — `try_lower_chain_spec.rs:23:40`
- `try_lower_cut_spec.rs` — `try_lower_cut_spec.rs:13:40`
- `try_lower_find_stmt_spec.rs` — `try_lower_find_stmt_spec.rs:31:40`
- `try_lower_getvar_len_spec.rs` — `try_lower_getvar_len_spec.rs:6:40`
- `try_lower_grep_spec.rs` — `try_lower_grep_spec.rs:8:40`
- `try_lower_head_tail_spec.rs` — `try_lower_head_tail_spec.rs:8:40`
- `try_lower_param_len_spec.rs` — `try_lower_param_len_spec.rs:6:40`
- `try_lower_param_op_spec.rs` — `try_lower_param_op_spec.rs:23:40`
- `try_lower_printf_repeat_spec.rs` — `try_lower_printf_repeat_spec.rs:7:40`
- `try_lower_sed_spec.rs` — `try_lower_sed_spec.rs:13:40`
- `try_lower_sort_spec.rs` — `try_lower_sort_spec.rs:9:40`
- `try_lower_tr_spec.rs` — `try_lower_tr_spec.rs:47:40`
- `try_lower_uniq_spec.rs` — `try_lower_uniq_spec.rs:7:40`
- `try_lower_wc_spec.rs` — `try_lower_wc_spec.rs:7:40`
- `try_lower_xargs_spec.rs` — `try_lower_xargs_spec.rs:10:40`
- `try_lower_yes_head_spec.rs` — `try_lower_yes_head_spec.rs:15:40`
- `try_normalize_let_cond_spec.rs` — `try_normalize_let_cond_spec.rs:15:40`
- `type_query_real.rs` — `type_query_real.rs:8:40`
- `used_before_decl_real.rs` — `used_before_decl_real.rs:20:40`
- `word_boundary.rs` — `word_boundary.rs:14:40`
